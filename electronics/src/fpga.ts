// Supply and ground balls only, keyed by the exact device and package.
// Sources below, by physical ball (the order of pin1, pin2, ... differs
// between imports). VCCBATT and reserved/configuration straps are excluded.
interface Package { pinout: string; supplies: Record<string, string> }
const packages: Record<string, Package> = {
  XC7A35TFTG256: {
    pinout: "https://www.xilinx.com/support/packagefiles/a7packages/xc7a35tftg256pkg.txt",
    supplies: {
      GND: "A1 A11 B8 C5 C15 D2 D12 E9 F6 F10 F16 G3 G9 G13 H6 J9 J11 K4 K6 K14 L1 L11 M8 N5 N15 P2 P12 R9 T6 T16",
      GNDADC_0: "G7",
      VCCADC_0: "G8",
      VCCAUX: "G10 J10 K11 L10",
      VCCBRAM: "E10 F11",
      VCCINT: "F7 F9 G6 H9 J6 K9 L8",
      VCCO_0: "L6",
      VCCO_14: "L16 M13 N10 P7 R14 T11",
      VCCO_15: "A16 B13 C10 E14 H15 J12",
      VCCO_34: "M3 R4 T1",
      VCCO_35: "A6 B3 D7 E4 F1 J2",
    },
  },
  XC7S25CSGA225: {
    pinout: "https://www.xilinx.com/support/packagefiles/s7packages/xc7s25csga225pkg.txt",
    supplies: {
      GND: "A1 A15 B8 C2 C12 D6 D14 E4 E7 E9 F6 F10 F13 G3 G7 H6 H10 J7 J13 K6 K8 K10 L2 L7 L9 M11 P4 P8 P13 R1 R15",
      GNDADC_0: "F8",
      VCCADC_0: "F9",
      VCCAUX: "L6 L8",
      VCCBRAM: "G6 J6",
      VCCINT: "E8 E10 F7 G10 H7 J10 K7 K9",
      VCCO_0: "E6 P5",
      VCCO_14: "J14 M12 P9",
      VCCO_15: "B7 C11 F12",
      VCCO_34: "C3 G2 L3",
    },
  },
  XC7Z010CLG400: {
    pinout: "https://www.xilinx.com/support/packagefiles/z7packages/xc7z010clg400pkg.txt",
    supplies: {
      GND: "A8 A18 B1 B11 C4 C14 K11 D17 E10 E20 F3 F7 G10 G12 G16 H7 H9 H11 H13 H19 J2 J8 J12 K5 K7 C9 K13 K15 L8 L12 L18 M1 M7 M11 M13 N4 N8 N10 N12 N14 P7 P9 P11 P13 P17 R8 R12 R20 T3 T7 T13 U6 U16 V9 V19 W2 W12 Y5 Y15",
      GNDADC_0: "J10",
      VCCADC_0: "J9",
      VCCAUX: "J11 L11 N9 P10 R9 N11",
      VCCBRAM: "G11 H10",
      VCCINT: "G13 H12 J13 K12 L13 M12 N13 P12 R13",
      VCCO_0: "K6",
      VCCO_13: "T8 U11 W7 Y10",
      VCCO_34: "N19 R15 T18 V14 W17 Y20",
      VCCO_35: "C19 F18 H14 J17 K20 M16",
      VCCO_DDR_502: "A3 D2 E5 G1 H4 L3 P2 R5 U1 V4",
      VCCO_MIO0_500: "B6 D7",
      VCCO_MIO1_501: "A13 B16 D12 E15",
      VCCPAUX: "G9 F8 H8 K8 M8",
      VCCPINT: "G7 J7 L7 N7 P8 R7",
      VCCPLL: "G8",
    },
  },
  T8F81: {
    pinout: "https://www.efinixinc.com/docs/t8_pinout-v3.4.xlsx",
    supplies: {
      GND: "A2 B1 B7 D1 D5 E4 E9 G2 G7 H1",
      VCC: "D4 E5 F2 F9 C1",
      VCCA_PLL: "A1",
      VCCIO1A: "J1",
      VCCIO1B: "B2",
      VCCIO2A: "A7",
      VCCIO2B: "H7",
    },
  },
  T20F256: {
    pinout: "https://www.efinixinc.com/docs/t20_pinout-v3.5.xlsx",
    supplies: {
      GND: "A1 A12 A16 A5 D15 D2 G10 G7 G8 G9 H10 H11 H8 H9 J1 J16 J8 J9 K10 K7 K8 L8 L9 N15 N2 R10 R7 T1 T13 T16 T4",
      VCC: "E9 F8 F9 J6 J7 K9",
      VCCA_BR: "K11",
      VCCA_TL: "F7",
      VCCA_TR: "G11",
      VCCIO1A: "K6",
      VCCIO1B_1C: "H6 H7",
      VCCIO1D_1E: "F6 G6",
      VCCIO3A_3B_3C: "E10 F10 F11",
      VCCIO3D_3E: "J10 J11",
      VCCIO4A: "L10 L11",
      VCCIO4B: "L6 L7",
    },
  },
  TI60F225: {
    pinout: "https://www.efinixinc.com/docs/ti60_pinout-v1.1.xlsx",
    supplies: {
      GND: "A1 R1 D3 J6 H7 G8 J8 H9 M13 A15 R15",
      VCC: "M3 H6 G7 J7 H8 G9 J9 E13",
      VCCAUX: "D4 L4 E11 M11",
      VCCA_BL: "L5",
      VCCA_BR: "L10",
      VCCA_TL: "E5",
      VCCA_TR: "G10",
      VCCIO1A: "L2 J4",
      VCCIO1B: "D2 F4",
      VCCIO2A: "D6 C7",
      VCCIO2B: "D9 C11",
      VCCIO33_BL: "P4",
      VCCIO33_BR: "N15",
      VCCIO33_TL: "B4",
      VCCIO33_TR: "B13",
      VCCIO3A: "G12 F14",
      VCCIO3B: "J11 L14",
      VCCIO4A: "N9 N11",
      VCCIO4B: "N5 N7",
    },
  },
};

/** Look up the ball map independently of the speed grade. Never infer the package from the family. */
export function fpgaPackage(mpn?: string): Package | undefined {
  const key = mpn?.toUpperCase().replace(/^(XC7[ASZ]\d+T?)-(?:L\d|\dL?)([A-Z]+\d+)[CIEQ]$/, "$1$2")
    .replace(/^(TI?\d+F\d+)[CIQ]\dL?X?$/, "$1");
  return key && Object.hasOwn(packages, key) ? packages[key] : undefined;
}

export function supplyBalls(pkg: Package) {
  return new Map(Object.entries(pkg.supplies).flatMap(([rail, balls]) =>
    balls.split(" ").map(ball => [ball, rail] as const)));
}

// Recommended operating conditions at the balls, in volts. Keep disjoint
// ranges separate (especially dual-voltage speed grades).
type Ranges = [number, number][];
const core: Ranges = [[0.95, 1.05]];
const aux: Ranges = [[1.71, 1.89]];
const trionIO: Ranges = [[1.71, 1.89], [2.38, 2.63], [3.14, 3.47]];

/** Call for a VCC group from the matched package's supply map. */
export function supplyRanges(pkg: Package, mpn: string, supply: string): Ranges {
  // Efinix DST8 v5.5 table 31 (F81), DST20 v6.0 tables 69–70 (F256).
  const low = /[CI]\dLX?$/i.test(mpn);
  if (pkg === packages.T8F81 || pkg === packages.T20F256) {
    if (supply.startsWith("VCCIO")) return trionIO;
    return pkg === packages.T8F81 || low ? [[1.05, 1.15]] : [[1.15, 1.25]];
  }
  // DSTi60 v3.9 table 35. HVIO banks have a different supply from HSIO.
  if (pkg === packages.TI60F225) {
    if (supply.startsWith("VCCIO33")) return [[1.71, 1.89], [2.375, 2.625], [2.85, 3.465]];
    if (supply.startsWith("VCCIO")) return [[1.14, 1.26], [1.283, 1.417], [1.425, 1.575], [1.71, 1.89]];
    if (supply === "VCCAUX") return [[1.75, 1.85]];
    return low ? [[0.82, 0.88]] : [[0.92, 0.98]];
  }
  // AMD DS181, DS189 and DS187 table 2. -2L Artix lowers only VCCINT.
  if (supply === "VCCINT" || supply === "VCCBRAM") {
    if (/-(1L|L1)/i.test(mpn)) return pkg === packages.XC7Z010CLG400 ? [[0.92, 1.05]] : [[0.92, 0.98]];
    if (pkg === packages.XC7A35TFTG256 && supply === "VCCINT" && /-(2L|L2)/i.test(mpn)) return [[0.87, 0.93], ...core];
    return core;
  }
  if (supply === "VCCPINT") return core;
  if (supply.startsWith("VCCO_DDR")) return [[1.14, 1.89]];
  if (supply.startsWith("VCCO_MIO")) return [[1.71, 3.465]];
  if (supply.startsWith("VCCO_")) return [[1.14, 3.465]];
  return aux;
}
