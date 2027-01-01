// What a part's package says about its height when no 3D model does.
//
// A part with no model (or whose model failed to load) has no measured
// height. When its footprint is a standard package, that package's maximum
// seated height bounds the part: a 0603 resistor is under 0.6 mm, an SOIC-8
// under 1.75 mm, a TO-220 standing on its shoulders 20.2 mm. That is still an estimate (the
// part's own datasheet may say less), so it stays heightSource "estimated":
// listed, drawn orange, and never enough for a height limit to pass. Every
// height here is the standard's or the maker family's MAXIMUM, never a
// typical value, so an enclosure built around it does not clip the part.
//
// Packages whose height is set by the variant or the assembly, not the
// footprint, are left out and keep the assumed 5 mm: tact switches (the
// actuator, 4.3 to 13+ mm), TO-92 (no lead shoulder: it sits where it is
// soldered), BGAs and LGAs, generic QFPs, electrolytic and radial parts,
// RJ45 and USB-A sockets, and pin headers (the post length is not set by the pitch).
//
// The footprint string is parsed by tscircuit's own footprinter, so every
// spelling it accepts (`SOIC8`, `sot23-5`, `1608_metric`, `cap0805`,
// `pinrow4_p2.54mm_female`) reads the same here as on the board.

import { fp, getFootprintSizes } from "@tscircuit/footprinter";

export interface PackageEstimate {
  /** Maximum height above the face the part sits on (mm). */
  heightMm: number;
  /** The package family it was read as (`SOIC narrow`, `0603 resistor`). */
  packageClass: string;
  /** Where the number comes from, said so a reader can check it. */
  source: string;
  /** tscircuit draws another body on these pads, a lower one: its generic model is not the part's height. */
  misdrawn?: true;
}

/** What is known of a part's package: its footprinter string and tscircuit ftype. */
export interface PackageInfo { footprint?: string; ftype?: string }

type Params = Record<string, any>;
type Rule = (q: Params) => PackageEstimate | null;
const est = (heightMm: number, packageClass: string, source: string): PackageEstimate => ({ heightMm, packageClass, source });
const mm = (v: unknown) => (typeof v === "number" ? v : typeof v === "string" ? Number.parseFloat(v) : NaN);

// Chip resistors by EIA (imperial) size: IEC 60115-8 / maker thick-film max thickness
// (0603: 0.45 +/- 0.1 mm). Other chip parts (MLCCs, chip inductors like Murata LQW18FT
// 1.3 mm in 0603, domed/side-look LEDs) are not bounded by their EIA footprint size and
// stay at the conservative fallback.
const CHIP_RESISTOR: Record<string, number> = {
  "01005": 0.15,
  "0201": 0.28,
  "0402": 0.4,
  "0504": 0.6,
  "0603": 0.6,
  "0805": 0.75,
  "1206": 0.75,
  "1210": 0.75,
  "1812": 0.8,
  "2010": 0.8,
  "2512": 0.85,
};
// A polarized chip is a molded tantalum. tscircuit draws a flat ceramic on its pads, 0.9 mm tall in 1206.
// The tallest case on each: KYOCERA AVX TAJ, case A 1.6 +0.2 mm, case B 1.9 +0.2 mm.
const TANTALUM: Record<string, [number, string]> = { "1206": [1.8, "A (EIA 3216-18)"], "1210": [2.1, "B (EIA 3528-21)"] };
const metricToImperial = new Map(getFootprintSizes().map((s: { metric: string; imperial: string }) => [s.metric, s.imperial]));

const fixed = (heightMm: number, packageClass: string, source: string): Rule => () => est(heightMm, packageClass, source);
const sot23 = fixed(1.45, "SOT-23", "JEDEC MO-178 (SOT-23-5/6) max height 1.45 mm, which also bounds TO-236 SOT-23-3 (1.12 mm)");
const sc70 = fixed(1.1, "SC-70", "JEDEC MO-203 (SC-70 / SOT-323 / SOT-363) max height 1.1 mm");
const tiny = fixed(0.6, "SOT-563/723/886/963", "SOT-563 max height 0.6 mm, the tallest of the sub-millimetre SOTs");
const sod123 = fixed(1.4, "SOD-123", "SOD-123 max height 1.35 mm (flat variants lower)");
const sod323 = fixed(1.1, "SOD-323", "SOD-323 max height 1.1 mm (flat variants lower)");
const do214 = fixed(2.62, "DO-214 (SMA/SMB/SMC)", "DO-214AC/AA/AB (SMA/SMB/SMC) max height 2.62 mm");
const qfn = fixed(1.0, "QFN", "JEDEC MO-220 (VQFN) max height 1.0 mm");
const sod882 = fixed(0.5, "SOD-882", "SOD-882 (DFN1006-2) max height 0.5 mm");
const minimelf = fixed(1.6, "MiniMELF", "SOD-80 (MiniMELF) body diameter max 1.6 mm, lying down");
const dpak = fixed(2.4, "DPAK", "JEDEC TO-252AA (DPAK) max height 2.39 mm");
const d2pak = fixed(4.9, "D2PAK", "JEDEC TO-263AB (D2PAK) max height 4.83 mm");
const to220 = fixed(20.2, "TO-220", "TO-220AB standing on its lead shoulders: body and tab up to 15.73 mm over shoulders up to 4.42 mm");
const dfn = fixed(1.2, "DFN/SON", "JEDEC MO-229 VDFN max height 1.0 mm; 1.2 mm also covers 5 x 6 mm power DFN/SON");
const soic: Rule = (q) => {
  const wide = (q.num_pins ?? 8) > 16 || mm(q.w) > 6.2 || q.fn === "ms013";
  return wide
    ? est(2.65, "SOIC wide", "JEDEC MS-013 (wide SOIC) max height 2.65 mm")
    : est(1.75, "SOIC narrow", "JEDEC MS-012 (narrow SOIC) max height 1.75 mm");
};

/** footprinter function -> its package's maximum height. */
const RULES: Record<string, Rule> = {
  soic, ms012: soic, ms013: soic,
  sop8: fixed(2.65, "SOP-8", "EIAJ 5.3 mm-body SOP-8 (about 2.1 mm), bounded by JEDEC MS-013 max height 2.65 mm"),
  ssop: fixed(2.0, "SSOP", "JEDEC MO-150 (SSOP) max height 2.0 mm"),
  tssop: fixed(1.2, "TSSOP", "JEDEC MO-153 (TSSOP) max height 1.2 mm"),
  msop: fixed(1.1, "MSOP", "JEDEC MO-187 (MSOP) max height 1.1 mm"),
  vssop: fixed(1.1, "VSSOP", "JEDEC MO-187 (MSOP / VSSOP) max height 1.1 mm"),
  qfn, mlp: qfn,
  dfn, son: dfn, vson: dfn, wson: dfn,
  lqfp: fixed(1.6, "LQFP", "JEDEC MS-026 (LQFP) max height 1.6 mm"),
  tqfp: fixed(1.6, "TQFP", "JEDEC MS-026 (TQFP, 1.0–1.4 mm bodies) max height 1.6 mm"),
  sot23, sot23w: sot23, sot25: sot23, sot: sot23, sot143: sot23, sot457: sot23,
  sot323: sc70, sot343: sc70, sot363: sc70,
  sot563: tiny, sot723: tiny, sot886: tiny, sot963: tiny,
  sot223: fixed(1.8, "SOT-223", "JEDEC TO-261AA (SOT-223) max height 1.8 mm"),
  sot89: fixed(1.6, "SOT-89", "JEDEC TO-243AA (SOT-89) max height 1.6 mm"),
  sod123, sod123f: sod123, sod123fl: sod123, sod123w: sod123,
  sod323, sod323f: sod323, sod323fl: sod323, sod323w: sod323, sod323he: sod323,
  sod523: fixed(0.8, "SOD-523", "SOD-523 max height 0.7 mm"),
  sod723: fixed(0.7, "SOD-723", "SOD-723 max height 0.6 mm"),
  sod923: fixed(0.5, "SOD-923", "SOD-923 max height 0.4 mm"),
  sod882, sod882d: sod882,
  sod128: fixed(1.1, "SOD-128", "SOD-128 max height 1.1 mm"),
  sod80: minimelf, minimelf,
  micromelf: fixed(1.2, "MicroMELF", "MicroMELF body diameter max 1.15 mm, lying down"),
  melf: fixed(2.5, "MELF", "DO-213AB (MELF) body diameter max 2.5 mm, lying down"),
  sma: do214, smb: do214, smc: do214,
  smf: fixed(1.1, "SMF", "DO-219AB (SMF) max height 1.0 mm"),
  dpak, to252: dpak, d2pak, to263: d2pak, to220, to220f: to220,
  dip: (q) => (mm(q.w) > 10
    ? est(6.35, "PDIP 600 mil", "JEDEC MS-011 (600 mil PDIP) max seated height 6.35 mm")
    : est(5.33, "PDIP 300 mil", "JEDEC MS-001 (300 mil PDIP) max seated height 5.33 mm")),
  hc49: fixed(13.5, "HC-49/U", "HC-49/U case max height 13.46 mm (an HC-49/S is about 3.5 mm)"),
  crystal: fixed(1.3, "SMD crystal", "4-pad 3225 / 5032 SMD crystals: 0.8 to 1.0 mm, up to 1.3 mm for tall variants"),
  usbcmidmount: fixed(3.5, "USB-C receptacle", "USB Type-C receptacle shells are about 3.3 mm tall; a mid-mount sinks part of that into the board"),
  usbmicro: fixed(3.0, "USB micro-B receptacle", "USB micro-B receptacle shells are 2.5 to 3.0 mm tall"),
};

/** tscircuit's footprinter parameters for a footprint string, or null when it is not one. */
export function parseFootprint(footprint: string): Params | null {
  try {
    const q = (fp.string(footprint) as any).json();
    return q && typeof q.fn === "string" ? q : null;
  } catch { return null; }
}

/**
 * The maximum height of a part's package, read from its footprinter string, or null when the
 * footprint is custom or its package's height is not bounded by the footprint. An estimate,
 * never a measurement.
 */
export function packageHeightEstimate(part: PackageInfo): PackageEstimate | null {
  const s = part.footprint?.trim();
  if (!s) return null;
  const q = parseFootprint(s);
  if (!q) return null;
  if (q.imperial || q.metric) {
    const size = q.imperial ? String(q.imperial) : metricToImperial.get(String(q.metric));
    const molded = q.polarized && size && (part.ftype ?? "simple_capacitor") === "simple_capacitor" ? TANTALUM[size] : undefined;
    if (molded) return { ...est(molded[0], `${size} tantalum`, `molded tantalum case ${molded[1]} max height ${molded[0]} mm`), misdrawn: true };
    const maxH = size && Object.hasOwn(CHIP_RESISTOR, size) ? CHIP_RESISTOR[size] : undefined;
    if (maxH === undefined) return null;
    const resistor = part.ftype === "simple_resistor" || (q.fn === "res" && /^res/i.test(s));
    return resistor
      ? est(maxH, `${size} resistor`, `EIA ${size} thick-film chip resistor max thickness ${maxH} mm`)
      : null;
  }
  return Object.hasOwn(RULES, q.fn) ? RULES[q.fn](q) : null;
}

/** How a package estimate reads in a part's heightNote. */
export const packageNote = (e: PackageEstimate) => `estimated ${e.heightMm} mm from ${e.source} (${e.packageClass} package, not measured)`;

/**
 * The guidance a build gives for through-hole leads no model reaches: IPC-A-610H Table 7-3
 * limits ordinary soldered leads but exempts connector leads, so users must check the datasheet
 * or assembly drawing and declare the real figure.
 */
export const IPC_LEAD_GUIDANCE = "IPC-A-610H Table 7-3 limits ordinary soldered leads to 2.5 mm (Class 2; 1.5 mm Class 3) but exempts connector leads when electrical clearance is met: check the datasheet or assembly drawing and declare the figure on the part with data-ink-lead-protrusion-mm or as pinnedComponents[].leadProtrusion in board-contract.json";
