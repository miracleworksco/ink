// Which chip package names may be drawn: those that mean one package, with pads held to that package's own leads.
//
// tscircuit's footprinter draws many names without knowing the package: `lqfp32` 0.5 mm apart (the usual part is 0.8),
// `ssop16` at 1.27 (0.65), `msop8` with its right side numbered from the wrong end. Others it draws right for one of the
// sizes a name is sold in (`lqfp64`, `vssop8`), and the chip of another misses every pad. It says nothing either way, and
// the board is dead. So a name is refused unless it leaves one package and its pads were checked; the refusal lists the
// sizes that exist, each as a string to copy. Nothing is redrawn here.
//
// Sizes, leads and pads are JEDEC's and the makers', as KiCad's library has them. A test holds
// every name and string here to the leads.

/** A size one name is sold in: what it is, and what to write for it. */
export type Size = [what: string, write: string];

/** LQFP and TQFP bodies (mm) and pitches by pin count: their leads end 1 mm outside the body. */
export const QUAD: Record<number, [w: number, h: number, pitch: number][]> = {
  32: [[7, 7, 0.8], [5, 5, 0.5]], 36: [[7, 7, 0.65]], 44: [[10, 10, 0.8]], 48: [[7, 7, 0.5]], 52: [[10, 10, 0.65], [14, 14, 1]],
  64: [[10, 10, 0.5], [7, 7, 0.4], [14, 14, 0.8]], 80: [[12, 12, 0.5], [14, 14, 0.65], [10, 10, 0.4]], 100: [[14, 14, 0.5], [12, 12, 0.4]],
  120: [[14, 14, 0.4]], 128: [[14, 14, 0.4], [14, 20, 0.5]], 144: [[20, 20, 0.5], [16, 16, 0.4]], 160: [[24, 24, 0.5]], 176: [[24, 24, 0.5], [20, 20, 0.4]],
  208: [[28, 28, 0.5]], 216: [[24, 24, 0.4]],
};
const quad = (fn: string, pins: number): Size[] => (QUAD[pins] ?? []).map(([w, h, p]) => [`${w} x ${h} mm, ${p} mm pitch`,
  `${fn}${pins}_w${w}mm_h${h}mm_p${p}mm_pl1.5mm_pw${p >= 0.8 ? 0.5 : p > 0.6 ? 0.4 : p === 0.5 ? 0.3 : 0.2}mm${w === h ? "" : "_lrpins38_tbpins26"}`]);

/** Two rows of leads: a body, the pin counts it comes in, and its pads as each name's function takes them. */
const SOIC: [what: string, pins: number[], pads: string][] = [
  ["3.9 mm wide, 1.27 mm pitch", [8, 14, 16], "_w6.9mm_p1.27mm_pl1.95mm_pw0.6mm"], ["7.5 mm wide, 1.27 mm pitch", [14, 16, 18, 20, 24, 28], "_w11.35mm_p1.27mm_pl2.05mm_pw0.6mm"],
  ["5.3 mm wide, 1.27 mm pitch", [8, 14, 16, 20, 24], "_w8.8mm_p1.27mm_pl1.625mm_pw0.6mm"],
];
const SSOP: typeof SOIC = [
  ["5.3 mm wide, 0.65 mm pitch", [8, 14, 16, 18, 20, 24, 28], "_w6.8mm_p0.65mm_pl1.9mm_pw0.4mm"], ["3.9 mm wide (QSOP), 0.635 mm pitch", [16, 20, 24, 28], "_w5.075mm_p0.635mm_pl1.625mm_pw0.4mm"],
  ["4.4 mm wide, 0.65 mm pitch", [20], "_w5.55mm_p0.65mm_pl1.55mm_pw0.4mm"],
];
const SMALL: typeof SOIC = [["3 x 3 mm, 0.65 mm pitch", [8], "_w2.6mm_p0.65mm_pl1.625mm_pw0.4mm"], ["3 x 3 mm, 0.5 mm pitch", [10], "_w2.75mm_p0.5mm_pl1.625mm_pw0.3mm"]];
const TSSOP: typeof SOIC = [
  ["4.4 mm wide, 0.65 mm pitch", [8, 14, 16, 20, 24, 28], "_w4.25mm_p0.65mm_pl1.475mm_pw0.4mm"], ["4.4 mm wide, 0.5 mm pitch", [20, 24, 28, 30, 38], "_w4.4mm_p0.5mm_pl1.475mm_pw0.3mm"],
  ["6.1 mm wide, 0.5 mm pitch", [28, 36, 40, 44, 48, 56, 64], "_w6.1mm_p0.5mm_pl1.475mm_pw0.3mm"], ["6.1 mm wide, 0.65 mm pitch", [24, 28, 30, 32, 36, 38, 40], "_w5.95mm_p0.65mm_pl1.475mm_pw0.4mm"], ...SMALL,
];
const rows = (table: typeof SOIC, fn: string, pins: number): Size[] => table.filter((r) => r[1].includes(pins)).map(([what, , pads]) => [what, `${fn}${pins}${pads}`]);

const SO = "kicad:Package_SO/", SOT = "kicad:Package_TO_SOT_SMD/", QFP = "kicad:Package_QFP/", THT = "kicad:Package_TO_SOT_THT/";
/** Sizes no name here can draw: KiCad's own footprints of them. */
const ELSEWHERE: Record<string, Size[]> = {
  soic8: [["7.5 mm wide, 11.5 mm over its leads", `${SO}SOIC-8_7.5x5.85mm_P1.27mm`]],
  sop8: [["6.6 mm wide, 2.54 mm pitch", `${SO}SOP-8_6.62x9.15mm_P2.54mm`]],
  vssop8: [["2.3 x 2 mm, 0.5 mm pitch", `${SO}VSSOP-8_2.3x2mm_P0.5mm`]],
  msop12: [["3 x 4 mm, 0.65 mm pitch", `${SO}MSOP-12_3x4.039mm_P0.65mm`]], msop16: [["3 x 4 mm, 0.5 mm pitch", `${SO}MSOP-16_3x4.039mm_P0.5mm`]],
  ssop48: [["7.5 mm wide, 0.635 mm pitch", `${SO}SSOP-48_7.5x15.9mm_P0.635mm`]],
  qfp44: [["10 x 10 mm, thick, 13.2 mm over its leads", `${QFP}PQFP-44_10x10mm_P0.8mm`]], qfp64: [["14 x 14 mm, thick, 17.2 mm over its leads", `${QFP}PQFP-64_14x14mm_P0.8mm`]],
  sot343: [["SC-70-4", `${SOT}SOT-343_SC-70-4`]], sot723: [["SOT-723", `${SOT}SOT-723`]], sot89_5: [["SOT-89-5", `${SOT}SOT-89-5`]], sot23_8: [["SOT-23-8", `${SOT}SOT-23-8`]], sot223_8: [["SOT-223-8", `${SOT}SOT-223-8`]],
};
/** How far apart a DIP's rows are, for the counts looked up. */
const DIP: Record<number, number[]> = { 24: [7.62, 15.24], 28: [7.62, 15.24], 32: [7.62, 15.24], 40: [15.24], 48: [15.24], 64: [15.24, 22.86] };
/** The sizes one of these names is sold in, the usual one first. */
export function sizesOf(fn: string, pins: number): Size[] {
  const own = fn === "lqfp" || fn === "tqfp" ? quad(fn, pins) : fn === "qfp" ? quad("lqfp", pins) : fn === "soic" || fn === "sop" ? rows(SOIC, "soic", pins)
    : fn === "ssop" ? rows(SSOP, "ssop", pins) : fn === "tssop" ? rows(TSSOP, "tssop", pins) : fn === "msop" || fn === "vssop" ? rows(SMALL, "tssop", pins)
    : fn === "dip" ? (DIP[pins] ?? []).map((w): Size => [`rows ${w} mm apart`, `dip${pins}_w${w}mm`]) : [];
  return [...own, ...(ELSEWHERE[`${fn}${pins}`] ?? [])];
}

/** Names that mean one package, drawn right as they are. */
export const CHECKED: Record<string, number[]> = { lqfp: [48, 208], tqfp: [48], qfp: [208], vssop: [10], dip: [4, 6, 8, 14, 16, 18, 20] };
/** Pin counts drawn right where the name gives a pitch of 0.5 mm. */
export const HALF: Record<string, number[]> = { lqfp: [32, 48, 64, 80, 100, 144, 176, 208], tqfp: [48, 64, 80, 100, 144] };
/** Families sold in too many sizes to list, each with pads that were checked, to copy and change. */
export const EXAMPLES: Record<string, string> = Object.fromEntries([
  ...["qfn", "mlp", "lcc", "quad"].map((fn) => [fn, "qfn16_w4mm_h4mm_p0.5mm_pl0.875mm_pw0.25mm for a 3 x 3 mm QFN-16, and _thermalpad1.7x1.7mm where the part has a metal pad under it"]),
  ...["dfn", "son", "vson", "wson"].map((fn) => [fn, "dfn8_w3.8mm_p0.5mm_pl0.85mm_pw0.25mm for a 3 x 3 mm DFN-8, and _thermalpad1.5x2.4mm where the part has a metal pad under it"]),
]);
const FAMILIES = new Set(["lqfp", "tqfp", "qfp", "soic", "sop", "ssop", "tssop", "msop", "vssop", ...Object.keys(EXAMPLES)]);
const ASK = "Give the land pattern from the part's datasheet (w, p, and each pad's pl and pw), or import the part (ink pcb import)";

/** Why a name is not drawn, or null where it is. */
export function refusal(name: string): string | null {
  const said = name.trim().toLowerCase(), no = (why: string) => `footprint "${name}" is not drawn: ${why}`;
  const list = (sizes: Size[]) => sizes.map(([what, write]) => `${write} (${what})`).join(", ");
  const sot = /^sot-?(343|723|89[-_]5|23[-_]8|223[-_]8)(_|$)/.exec(said);
  if (sot) return no(`tscircuit places or numbers its pads unlike the package. Write ${ELSEWHERE[`sot${sot[1].replace("-", "_")}`][0][1]}`);
  // tscircuit reads the pin count of `SOT23_5` in small letters only, and draws three pads.
  if (/[A-Z]/.test(name) && /^sot\d+_\d+(_|$)/.test(said)) return no(`tscircuit misses its pin count in capitals. Write ${said}`);
  const to = /^(to-?220f?|to-?252|dpak|to-?263|d2pak)[-_]?(\d+)(_|$)/.exec(said);
  if (to) {
    // Drawn on one row at the pitch of the three-lead part, whatever the count.
    const n = Number(to[2]), smd = /252|dpak/.test(to[1]) && !/d2pak/.test(to[1]) ? "TO-252" : /263|d2pak/.test(to[1]) ? "TO-263" : null, f = to[1].endsWith("f") ? "F" : "";
    if (!(smd ? [2, 3] : [3]).includes(n)) {
      const own: Size[] = smd ? (({ "TO-252-5": [["", `${SOT}TO-252-5_TabPin3`]], "TO-263-5": [["", `${SOT}TO-263-5_TabPin3`]], "TO-263-7": [["", `${SOT}TO-263-7_TabPin4`]] } as Record<string, Size[]>)[`${smd}-${n}`] ?? [])
        : [2, 4, 5].includes(n) ? [["", `${THT}TO-220${f}-${n}_Vertical`]] : [];
      return no(`tscircuit's pads for ${n} leads were checked against no part. ${own.length ? `Write ${own[0][1]}, if the part's leads are formed so,` : ASK.replace(/\.$/, "")}${own.length ? " or draw its datasheet's land pattern" : ""}`);
    }
  }
  if (/^(bga|lga)-?\d*$/.test(said)) return no("it does not say its grid and pitch. Give them, as in bga64_grid8x8_p0.8mm, and compare the pads with the part's datasheet");
  if (/^(sot|do-?219ad|smbf|sod-?723|usba|usbmicro|smdpushbutton)$/.test(said)) return no(`its pads were checked against no part. ${ASK}`);

  const [head, ...params] = said.split(/_(?![^(]*\))/), m = /^([a-z]+?)-?(\d+)?$/.exec(head);
  if (!m) return null;
  // JEDEC's numbers name a width, in several pin counts.
  const jedec = /^ms-?0?(12|13)/.exec(said);
  if (jedec) return no(`it is JEDEC's name for a width, sold in several pin counts. Write ${list([8, 14, 16, 18, 20, 24, 28].flatMap((n) => sizesOf("soic", n).filter(([what]) => what.startsWith(jedec[1] === "12" ? "3.9" : "7.5"))))}`);
  const fn = m[1], pins = Number(m[2]);
  const has = (...keys: string[]) => keys.some((key) => params.some((p) => new RegExp(`^${key}[\\d.(]`).test(p))), sizes = sizesOf(fn, pins);
  if (fn === "dip") {
    if (CHECKED.dip.includes(pins) || has("w") || params.includes("wide") || params.includes("narrow")) return null;
    return no(sizes.length ? `it does not say how far apart its rows are. Write the one in the part's datasheet, such as ${list(sizes)}` : `no part of ${pins} pins was checked. Give w, the distance between its rows`);
  }
  if (!FAMILIES.has(fn)) return null;
  // Pads given in full are their author's own, from a datasheet or an import. An import leaves out the pitch where it is
  // the name's own, and says how its pads are shaped or turned: `qfn48_pillpads_h10.2mm_pw0.27mm_pl1.5mm`. An MSOP's and an SON's are numbered wrongly whatever is given.
  const wide = has("w") || (has("h") && ["lqfp", "tqfp", "qfp", "qfn", "mlp", "quad", "lcc"].includes(fn));
  if (fn !== "msop" && fn !== "son" && wide && has("pl") && has("pw") && (has("p") || fn === "soic" || (["qfn", "dfn"].includes(fn) && params.some((p) => /^(pillpads|pin1location)/.test(p))))) return null;
  // What does not move a pad, such as a thermal pad, changes nothing.
  if (CHECKED[fn]?.includes(pins) && !has("w", "h", "p", "pl", "pw", "px", "py", "grid")) return null;
  // tscircuit draws these as LQFPs of 0.5 mm pitch: right where the name says that pitch, and one size has it.
  if (HALF[fn]?.includes(pins) && !has("pl", "pw", "px", "py", "grid")) {
    const given = (key: string) => params.map((p) => new RegExp(`^${key}(\\d*\\.?\\d+)(mm)?$`).exec(p)).find(Boolean), side = (key: string, size: number) => !has(key) || Number(given(key)?.[1]) === size;
    if (Number(given("p")?.[1]) === 0.5 && QUAD[pins].filter(([w, h, p]) => p === 0.5 && side("w", w) && side("h", h)).length === 1) return null;
  }
  if (EXAMPLES[fn]) return no(`a pin count alone names no one ${fn.toUpperCase()}. ${ASK}. For instance, ${EXAMPLES[fn]}`);
  if (!sizes.length) return no(`Ink knows no ${fn.toUpperCase()} of ${pins || "that many"} pins. ${ASK}`);
  if (sizes.length === 1) return no(`tscircuit's pads for it are not the package's. One size of it was checked. Write ${list(sizes)}`);
  return no(`it is sold in ${sizes.length} sizes, and a chip of one misses the pads of another. Write the one in your part's datasheet: ${list(sizes)}`);
}

const INSTALLED = Symbol.for("ink.electronics.footprintNames");
/** Have a compile's footprinter refuse those names: every part of tscircuit asks it by `fp.string`. A saved board is still read. */
export function installFootprintNames(footprinter: any) {
  const draw = footprinter?.string;
  if (typeof draw !== "function" || footprinter[INSTALLED]) return;
  footprinter[INSTALLED] = true;
  footprinter.string = (name: string, ...rest: unknown[]) => {
    const why = refusal(name);
    if (why) throw new Error(why);
    return draw(name, ...rest);
  };
}
