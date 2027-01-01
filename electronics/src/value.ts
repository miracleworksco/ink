// Component values as people write them: SI ("4.7k", "100nF", "500mV"), scientific
// ("1e3") and IEC 60062 RKM codes, where the multiplier letter stands in for the
// decimal point ("4k7" = 4.7 kΩ, "2R2" = 2.2 Ω, "R47" = 0.47 Ω, "4u7" = 4.7 µF,
// "3V3" = 3.3 V, "32k768" = 32.768 kHz). tscircuit 0.0.3296 reads the digits before
// the first letter and drops the rest ("4k7" → 4 kΩ, "1e3" → 1, "10uf" → 10 F), so a
// board's values are read here, and what is not read here is refused (tsci-footprint-preload.mjs).

export type ValueUnit = "Ω" | "F" | "H" | "V" | "A" | "Hz";

const PREFIX_EXP: Record<string, number> = { p: -12, n: -9, u: -6, "µ": -6, "μ": -6, m: -3, k: 3, K: 3, M: 6, G: 9, T: 12 };
// The unit's own letter marks the point at ×1 ("2R2", "3V3", "1A5"); hertz has none.
const MARK: Record<ValueUnit, string> = { "Ω": "Rr", F: "F", H: "H", V: "Vv", A: "A", Hz: "" };
const SYMBOL: Record<ValueUnit, string> = { "Ω": "Ω|[Oo][Hh][Mm][Ss]?|R", F: "[Ff]", H: "[Hh]", V: "[Vv]", A: "[Aa]", Hz: "[Hh][Zz]" };
/** One of each, as a message shows it. */
export const VALUE_EXAMPLE: Record<ValueUnit, string> = { "Ω": "4.7k", F: "100nF", H: "10uH", V: "3.3V", A: "500mA", Hz: "16MHz" };

const GRAMMAR = new Map((Object.keys(MARK) as ValueUnit[]).map((u) => {
  const letters = `[pnuµμmkKMGT${MARK[u]}]`;
  return [u, new RegExp(`^([+-]?)(\\d*)(?:\\.(\\d*))?(?:[eE]([+-]?\\d+))?\\s*(${letters})?(\\d*)\\s*(?:${SYMBOL[u]})?$`)];
}));

/** `text` in base units (ohms, farads, henries, volts, amperes, hertz), or null when it is no value in `unit`. */
export function parseValue(text: string, unit: ValueUnit): number | null {
  // The ohm sign (U+2126) and the kelvin sign are other codes for the letters Ω and K: NFC makes them those. NFKC would read "10²" as 102.
  const m = GRAMMAR.get(unit)!.exec(text.normalize("NFC").trim());
  if (!m) return null;
  const [, sign, int, dec, exp, letter, frac] = m;
  // Digits on one side of the point at most once: "4.7k", "4k7", "R47" but never "4.7k3" or "1e3k7".
  if (!int && !dec && !frac) return null;
  if (frac && (!letter || dec !== undefined || exp !== undefined)) return null;
  if (exp !== undefined && !int && !dec) return null;
  const shift = (letter ? PREFIX_EXP[letter] ?? 0 : 0) + Number(exp ?? 0);
  const v = Number(`${sign}${int || 0}.${dec || frac || 0}e${shift}`);
  return Number.isFinite(v) ? v : null;
}
