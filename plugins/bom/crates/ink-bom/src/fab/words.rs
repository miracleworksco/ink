//! What a part's name, material, and notes say: head nouns, material families, densities, and
//! explicit process / buy wording.

use super::Route;
use crate::types::FabProcess;

pub(super) const PRINT_MATERIALS: &[&str] =
    &["pla", "petg", "abs", "asa", "tpu", "nylon", "pa12", "pa6", "pa66", "resin", "cf-petg", "cf-nylon", "tpe", "pc-abs", "pla+", "hips", "pva"];
pub(super) const MACHINED_MATERIALS: &[&str] = &[
    "aluminum",
    "aluminium",
    "6061",
    "7075",
    "6063",
    "5052",
    "steel",
    "stainless",
    "304",
    "316",
    "4140",
    "1018",
    "brass",
    "bronze",
    "copper",
    "titanium",
    "delrin",
    "acetal",
    "pom",
    "polycarbonate",
    "garolite",
    "g10",
    "fr4",
    "carbon-fiber",
    "carbon",
    "hdpe",
    "uhmw",
    "peek",
    "ptfe",
    "17-4ph",
    "4130",
    "42crmo4",
    "chromoly",
    "c932",
    "oilite",
    "sae-841",
    "wood",
    "hardwood",
    "walnut",
    "maple",
    "oak",
    "birch",
    "plywood",
    "mdf",
    "silicone",
    "vmq",
];
pub(super) const MACHINED_HINTS: &[&str] =
    &["machined", "machine", "cnc", "sheet", "plate", "bracket", "shaft", "spacer", "tube", "billet", "milled", "turned", "laser", "waterjet"];
pub(super) const TURNED_NAMES: &[&str] = &["shaft", "pin", "spacer", "collar", "bushing", "axle", "roller", "standoff", "spindle", "dowel", "hub", "ring", "sleeve", "pulley"];
pub(super) const NOT_FABRICATED: &[&str] = &["harness", "cable", "wire", "cord", "rope"];
/// Head nouns of wound wire, unless the material is one a printer uses.
pub(super) const COILS: &[&str] = &["coil", "winding"];
/// Head nouns of parts one buys rather than makes; without a catalog record they stay unclassified.
pub(super) const PURCHASED: &[&str] =
    &["motor", "servo", "switch", "microswitch", "sensor", "encoder", "battery", "camera", "bearing", "stepper", "actuator", "belt", "chain", "pcb", "board"];
/// Trailing positional or generic wrapper suffixes ignored when finding a part name's head noun
/// (`limit-switch-left` -> `switch`, `belt-guard-front` -> `guard`, `camera-module` -> `camera`,
/// `chain-loop` -> `chain`, `rope-span` -> `rope`).
/// Structural nouns (`top`, `bottom`, `back`, `side`, `end`) are intentionally NOT peeled so
/// fabricated lids/covers like `battery-top`, `camera-back`, and `motor-end` stay fabricated.
const TRAILING_QUALIFIERS: &[&str] = &["left", "right", "front", "rear", "upper", "lower", "inner", "outer", "lh", "rh", "fl", "fr", "rl", "rr", "loop", "run", "span", "strand"];
const WRAPPER_SUFFIXES: &[&str] = &["module", "pack", "unit", "assy", "assembly"];
/// Leading structural/fabricated part nouns that remain the true head noun even when followed by a
/// side or component qualifier (`plate-belt` -> `plate`, `bracket-motor` -> `bracket`,
/// `mount-camera` -> `mount`, `guard-chain` -> `guard`).
const STRUCTURAL_PREFIXES: &[&str] =
    &["plate", "bracket", "mount", "frame", "wall", "housing", "cover", "guard", "brace", "panel", "rail", "block", "flange", "gusset", "stanchion", "cheek", "chute", "shroud"];

/// Non-metal engineering plastics and composites that must never be heuristically routed to
/// `FabProcess::SheetMetal` (even if their name contains "sheet", e.g. a polycarbonate hood sheet).
pub(super) const NON_METAL_MATERIALS: &[&str] = &[
    "polycarbonate",
    "pc",
    "acrylic",
    "delrin",
    "acetal",
    "pom",
    "hdpe",
    "uhmw",
    "nylon",
    "pa6",
    "pa66",
    "pa12",
    "peek",
    "ptfe",
    "garolite",
    "g10",
    "fr4",
    "carbon-fiber",
    "carbon",
    "abs",
    "pla",
    "pla+",
    "petg",
    "asa",
    "tpu",
    "tpe",
    "resin",
    "wood",
    "plywood",
    "mdf",
    "hardwood",
    "walnut",
    "maple",
    "oak",
    "birch",
    "silicone",
    "vmq",
];

/// Words of stock prose that give the stock's form or size rather than its material.
const STOCK_FORM_WORDS: &[&str] =
    &["round", "bar", "rod", "sheet", "plate", "strip", "tube", "blank", "turning", "stock", "billet", "flat", "hex", "square", "angle", "channel", "extrusion", "block"];

/// Lowercase tokens of `s`, split on anything but letters, digits, `+` and `-`; hyphenated words
/// also yield their parts (`"aluminum-6061"` gives `aluminum-6061`, `aluminum`, `6061`).
pub(super) fn tokens(s: &str) -> Vec<String> {
    let lower = s.to_ascii_lowercase();
    let mut out = Vec::new();
    for w in lower.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '+')).filter(|w| !w.is_empty()) {
        out.push(w.to_owned());
        if w.contains('-') {
            out.extend(w.split('-').filter(|p| !p.is_empty()).map(str::to_owned));
        }
    }
    out
}

/// Split an identifier on non-alphanumeric separators, camelCase transitions (`beltA` -> `belt`, `a`;
/// `limitSwitch` -> `limit`, `switch`), and letter/digit transitions (`motor2` -> `motor`, `2`).
fn split_words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut prev: Option<char> = None;
    for c in s.chars() {
        if !c.is_ascii_alphanumeric() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            prev = None;
            continue;
        }
        let split = prev.is_some_and(|p| (p.is_ascii_lowercase() && c.is_ascii_uppercase()) || (p.is_ascii_alphabetic() != c.is_ascii_alphabetic()));
        if split && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        cur.push(c.to_ascii_lowercase());
        prev = Some(c);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Normalize simple English plurals (`belts` -> `belt`, `switches` -> `switch`, `batteries` -> `battery`).
fn singularize(w: &str) -> String {
    if let Some(stem) = w.strip_suffix("ies")
        && stem.len() >= 3
    {
        return format!("{stem}y");
    }
    if let Some(stem) = w.strip_suffix("es")
        && (stem.ends_with("ch") || stem.ends_with("sh") || stem.ends_with("ss") || stem.ends_with('x'))
    {
        return stem.to_owned();
    }
    if let Some(stem) = w.strip_suffix('s')
        && !stem.ends_with('s')
        && stem.len() >= 3
    {
        return stem.to_owned();
    }
    w.to_owned()
}

/// The head noun of an English compound part name (`belt-guard` -> `guard`, `gt2-belt-1` -> `belt`,
/// `beltA` -> `belt`, `motor2` -> `motor`, `wire-harness-rear` -> `harness`, `camera-module` -> `camera`).
/// Trailing numeric indices, single-character tags, positional adjectives, and at most one generic
/// wrapper suffix (`module`/`pack`/`unit`/`assy`) are peeled so modifiers do not override the actual
/// part noun.
pub(super) fn head_noun(s: &str) -> Option<String> {
    let words = split_words(s);
    let mut i = words.len();
    while i > 0 {
        let w = words[i - 1].as_str();
        if w.len() == 1 || w.chars().all(|c| c.is_ascii_digit()) || TRAILING_QUALIFIERS.contains(&w) {
            i -= 1;
        } else {
            break;
        }
    }
    if i > 1 && WRAPPER_SUFFIXES.contains(&words[i - 1].as_str()) {
        i -= 1;
    }
    if i >= 2 {
        let first = singularize(&words[0]);
        if STRUCTURAL_PREFIXES.contains(&first.as_str()) {
            return Some(first);
        }
    }
    (i > 0).then(|| singularize(&words[i - 1]))
}

pub(super) fn has_any(toks: &[String], words: &[&str]) -> Option<String> {
    words.iter().find(|w| toks.iter().any(|t| t == *w)).map(|w| w.to_string())
}

/// True when `text` explicitly names a fabrication process (3D printing, CNC, laser/waterjet, or sheet metal).
pub(crate) fn is_explicit_fab_process(text: &str) -> bool {
    explicit_route(text).is_some()
}

/// True when `text` explicitly marks a body as purchased / COTS / cut-to-length stock / in-house shop prep.
pub(crate) fn is_explicit_buy_process(text: &str) -> bool {
    ink::lang::fabrication::Process::bought(text)
}

/// True when an `(attr stock ...)` note describes cut-to-length / light in-house shop prep
/// (sawing, cutting, drilling, tapping) rather than outsourced CNC/laser/waterjet/sheet-metal fab.
pub(crate) fn is_cut_stock_shop_prep_note(text: &str) -> bool {
    let l = text.to_ascii_lowercase();
    let has_cut = l.contains("cut") || l.contains("saw") || l.contains("length") || l.contains("shorten") || l.contains("trim");
    let has_fab = ["cnc", "mill", "waterjet", "water-jet", "laser", "plasma", "lathe", "turn", "pocket", "machin", "weld", "bend", "brake", "formed"].iter().any(|w| l.contains(w));
    has_cut && !has_fab
}

pub(super) fn note_says_bought(note: Option<&str>) -> bool {
    let Some(n) = note else { return false };
    let l = n.to_ascii_lowercase();
    l.contains("bought") || l.contains("not machined") || l.contains("purchased") || l.contains("off-the-shelf")
}

pub(super) fn explicit_route(text: &str) -> Option<Route> {
    use ink::lang::fabrication::Process;
    Some(match Process::read(text)? {
        Process::Print | Process::Fdm | Process::Sla | Process::Sls | Process::Mjf => Route::Print,
        Process::Cnc => Route::Machine(None),
        Process::Mill => Route::Machine(Some(FabProcess::CncMill)),
        Process::Turn => Route::Machine(Some(FabProcess::CncTurn)),
        Process::Laser | Process::Cut => Route::Machine(Some(FabProcess::LaserCut)),
        Process::Sheet => Route::Machine(Some(FabProcess::SheetMetal)),
        Process::Mold => return None,
    })
}

/// Density (g/cm³) and where it came from, for a material name: `std/materials.ink` for the
/// whole name or an adjacent word pair (`7075 aluminium`), then the typical densities std lacks
/// (alloy numbers, woods, composites), then std for any single word. Words keep their hyphens, so
/// `cf-nylon` or `pc-abs` never reads as `nylon` or `abs`.
pub fn material_density(material: &str) -> Option<(f64, String)> {
    let name = material.trim();
    let std = |n: &str| {
        let (v, n) =
            ink::materials::lookup(n).map(|v| (v, n.to_owned())).or_else(|| ink::materials::instead(n).and_then(|to| Some((ink::materials::lookup(to)?, to.to_owned()))))?;
        let d = v.get("density").and_then(serde_json::Value::as_f64).filter(|d| *d > 0.0)?;
        Some((density_g_cm3(d), format!("std/materials.ink {n}")))
    };
    let lower = name.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '+'))).filter(|w| !w.is_empty()).collect();
    let pairs = words.windows(2).flat_map(|w| [format!("{}-{}", w[0], w[1]), format!("{}-{}", w[1], w[0])]);
    let whole = [name.to_owned(), words.join("-")].into_iter().chain(pairs).find_map(|n| std(&n));
    let toks = tokens(name);
    let has_steel = toks.iter().any(|t| t == "steel");
    let table: &[(&[&str], f64)] = &[
        (&["cf-petg"], 1.30),
        (&["cf-nylon"], 1.15),
        (&["pc-abs"], 1.15),
        (&["pla+"], 1.24),
        (&["asa"], 1.07),
        (&["tpe"], 1.21),
        (&["pa6"], 1.14),
        (&["resin"], 1.15),
        (&["15-5ph"], 7.80),
        (&["oilite", "sae-841"], 6.60),
        (&["oak"], 0.75),
        (&["maple", "hardwood"], 0.70),
        (&["birch"], 0.67),
        (&["mdf"], 0.75),
        (&["plywood"], 0.60),
        (&["wood"], 0.65),
        (&["7075"], 2.81),
        (&["5052"], 2.68),
        (&["6063"], 2.69),
        (&["6061"], 2.70),
        (&["304", "316"], 8.00),
        (&["4140", "4130", "1018", "1215", "42crmo4", "chromoly"], 7.85),
        (&["titanium"], 4.43),
        (&["garolite", "g10", "fr4"], 1.85),
        (&["carbon-fiber", "carbon"], 1.55),
        (&["uhmw"], 0.93),
    ];
    let typical = || {
        table
            .iter()
            .find(|(ws, _)| ws.iter().any(|w| toks.iter().any(|t| t == *w && !(*w == "carbon" && has_steel))))
            .map(|(ws, d)| (*d, format!("typical reference density for {}", ws[0])))
    };
    // (A family's name is no grade's, and std has none by it: its commonest grade stands for how heavy it is, and is named.)
    // (Other words with a hyphen are left alone: an "aluminum-filled" plastic is no aluminum.)
    let family = |word: &str| {
        let word = if word == "stainless-steel" { "stainless" } else { word };
        let (_, grade) = [("aluminum", "aluminum-6061"), ("aluminium", "aluminum-6061"), ("stainless", "stainless-304")].into_iter().find(|f| f.0 == word)?;
        std(grade).map(|(d, _)| (d, format!("typical reference density for {word}, of {grade}")))
    };
    whole.or_else(typical).or_else(|| words.iter().find_map(|w| std(w).or_else(|| family(w))))
}

/// A density in g/cm³ from Ink's internal g/mm³, g/cm³, or kg/m³.
pub fn density_g_cm3(d: f64) -> f64 {
    if d < 0.05 {
        d * 1000.0
    } else if d > 50.0 {
        d / 1000.0
    } else {
        d
    }
}

/// The material a part's `material-note` (else its `attr stock`) names, cleaned to a short label:
/// its first clause, without leading sizes or the stock form that follows the material
/// (`"17-4PH (AMS 5643) H1025 stainless round bar, ..."` gives `"17-4PH (AMS 5643) H1025 stainless"`,
/// `"black walnut turning blank 35 x 35 x 120 mm"` gives `"black walnut"`). `None` when the prose
/// names no known material (`"bent 1.2 mm sheet"`).
pub fn stated_material(material_note: Option<&str>, stock: Option<&str>) -> Option<String> {
    [material_note, stock].into_iter().flatten().find_map(material_clause)
}

fn material_clause(text: &str) -> Option<String> {
    let clause = text.split([',', ';']).next()?.trim();
    let is_size = |w: &str| {
        let l = w.to_ascii_lowercase();
        w.chars().next().is_some_and(|c| c.is_ascii_digit() && !w.chars().any(|c| c.is_ascii_alphabetic() && !matches!(c, 'x' | 'X')))
            || matches!(l.as_str(), "x" | "mm" | "in" | "in." | "inch" | "ft" | "cm" | "m")
    };
    let is_form = |w: &str| STOCK_FORM_WORDS.contains(&w.to_ascii_lowercase().as_str());
    let ws: Vec<&str> = clause.split_whitespace().skip_while(|w| is_size(w) || is_form(w)).collect();
    // The label ends at the stock form, or at a size (`35 x 35`, `120 mm`) after the material.
    let sized = |i: usize| is_size(ws[i]) && ws.get(i + 1).is_some_and(|n| is_size(n));
    let end = (0..ws.len()).find(|&i| is_form(ws[i]) || sized(i)).unwrap_or(ws.len());
    let label = ws[..end].join(" ");
    let toks = tokens(&label);
    let names = material_density(&label).is_some()
        || [PRINT_MATERIALS, MACHINED_MATERIALS, NON_METAL_MATERIALS].iter().any(|list| has_any(&toks, list).is_some())
        || toks.iter().any(|t| matches!(t.as_str(), "bronze" | "stainless" | "steel" | "aluminum" | "aluminium" | "brass" | "copper" | "titanium"));
    (names && !label.is_empty()).then_some(label)
}
