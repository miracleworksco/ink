//! What a design writes on a part in words, read as far as the bill can answer it. A clause is read only when every word of it is known:
//! one stray word, sign or letter of another script, and the line is held with the clause shown. That holds too much now and then. A wrong part would cost more.

use crate::adapter::{alloy_without_temper, aluminum, ascii_words, known_temper, one_temper, sheet_tempers, wrought_aluminum};
use crate::bom::holds::{clauses, lines, words};
use crate::bom::{FabProcess, MachinedPart, PrintPart};

/// Sizes agree within this, mm: a gauge said in inches, or a drawing's last digit.
const SAME_MM: f64 = 0.05;

/// What stock is called, and that a part comes out of it. None of these changes the part.
const STOCK: [&str; 11] = ["plate", "sheet", "bar", "block", "billet", "stock", "solid", "from", "machined", "cut", "alloy"];

/// The finishes that a shop is asked for by name, on a part that is quoted by hand. A shop's own cart takes none of them.
const FINISHES: [&str; 9] = ["black anodized", "clear anodized", "natural anodized", "black oxide", "zinc plated", "nickel plated", "passivated", "deburred", "as machined"];

fn unread(line: &str, clause: &str) -> String {
    format!("the design says “{}”, and “{clause}” is not read here: say it in the part's material or process, or leave it out if the model shows it", line.trim())
}

/// The first of the notes on a machined part that is not all read. `stock` is its material, with the temper that the note gives it.
pub(super) fn unread_of_machined(part: &MachinedPart, stock: &str) -> Option<String> {
    let note = part.material_note.as_deref();
    let known = |clause: &str| Clause::of(clause).said_of(part, stock);
    let all: Vec<_> = lines(note, &part.design_notes).collect();
    let stray = all.iter().find_map(|(line, says)| clauses(says).find(|c| !known(c)).map(|c| unread(line, c)));
    // A part has one surface: two that are each known are one too many.
    let mut surfaces: Vec<String> = all.iter().flat_map(|(_, says)| clauses(says)).filter_map(|c| finish(&Clause::of(c))).filter(|f| f != "deburred").collect();
    surfaces.dedup();
    stray.or_else(|| (surfaces.len() > 1).then(|| format!("the design says both “{}” and “{}”: say which", surfaces[0], surfaces[1])))
}

/// Of a print, only its own material and the stock of a print, filament, are known words.
pub(super) fn unread_of_print(part: &PrintPart) -> Option<String> {
    let known = |clause: &str| words(clause).is_some_and(|all| all.iter().all(|w| w == "filament" || has_word(&part.material, w)));
    lines(None, &part.design_notes).find_map(|(line, says)| clauses(says).find(|c| !known(c)).map(|c| unread(line, c)))
}

fn finish(clause: &Clause) -> Option<String> {
    let said = clause.words.join(" ").replace("anodised", "anodized");
    (clause.sizes.is_empty() && FINISHES.contains(&said.as_str())).then_some(said)
}

/// What a material still leaves open: `steel` is hundreds of them, and `6061` comes in tempers of a half and of a sixth of the strength.
/// As in a note, a word that is not known holds the part: `TBD steel`, `6061-T6 or 7075-T6`, `6061-T6?`.
pub(super) fn material_open(material: &str) -> Option<String> {
    // The kinds and forms that a material is of, which settle none.
    const KINDS: [&str; 46] = [
        "aluminum",
        "aluminium",
        "alu",
        "al",
        "steel",
        "stainless",
        "ss",
        "carbon",
        "alloy",
        "mild",
        "tool",
        "spring",
        "cast",
        "iron",
        "metal",
        "brass",
        "bronze",
        "copper",
        "titanium",
        "ti",
        "zinc",
        "magnesium",
        "plastic",
        "polymer",
        "resin",
        "wood",
        "rubber",
        "foam",
        "sheet",
        "plate",
        "bar",
        "rod",
        "tube",
        "stock",
        "filament",
        "annealed",
        "ph",
        "grade",
        "aisi",
        "sae",
        "astm",
        "din",
        "jis",
        "uns",
        "en",
        "aw",
    ];
    // Those that a shop is asked for by the name alone.
    const NAMES: [&str; 56] = [
        "abs",
        "asa",
        "pla",
        "petg",
        "pet",
        "tpu",
        "tpe",
        "pc",
        "polycarbonate",
        "pom",
        "acetal",
        "delrin",
        "nylon",
        "pa",
        "pa6",
        "pa11",
        "pa12",
        "pa66",
        "peek",
        "pei",
        "ultem",
        "ptfe",
        "teflon",
        "hdpe",
        "uhmw",
        "pe",
        "pp",
        "polypropylene",
        "polyethylene",
        "pvc",
        "pmma",
        "acrylic",
        "hips",
        "silicone",
        "vmq",
        "nbr",
        "buna",
        "fkm",
        "viton",
        "epdm",
        "urethane",
        "polyurethane",
        "neoprene",
        "garolite",
        "g10",
        "fr4",
        "fiber",
        "glass",
        "mdf",
        "plywood",
        "hardwood",
        "walnut",
        "maple",
        "oak",
        "birch",
        "phenolic",
    ];
    // What a named one is filled with, and its color.
    const QUALITIES: [&str; 20] =
        ["cf", "gf", "gf10", "gf15", "gf20", "gf30", "cf10", "cf15", "cf20", "cf30", "n", "esd", "black", "white", "gray", "grey", "red", "blue", "clear", "natural"];
    // Grades of a letter or three and a digit or two. The longer ones are known by their form: `4140`, `SUS303`, `316L`.
    const GRADES: [&str; 25] = [
        "s20c", "s35c", "s45c", "s50c", "s55c", "c45", "ck45", "a2", "a6", "a36", "d2", "h13", "l6", "m2", "o1", "o2", "s7", "w1", "mic6", "adc10", "adc12", "suj2", "skd11",
        "wc94", "co6",
    ];
    let mut text = material.to_ascii_lowercase();
    // The stainless steels that go by two numbers.
    for (two, one) in [("17-4", " ss174 "), ("17.4", " ss174 "), ("15-5", " ss155 "), ("13-8", " ss138 "), ("18-8", " ss188 ")] {
        text = text.replace(two, one);
    }
    let said: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    if said.iter().all(|w| KINDS.contains(w)) {
        return Some(format!("its material is only “{material}”: say which"));
    }
    let light = aluminum(&text) || said.iter().any(|w| wrought_aluminum(w));
    let number = |w: &str| {
        let bare = w.trim_start_matches(|c: char| c.is_ascii_lowercase());
        let digits = bare.bytes().take_while(u8::is_ascii_digit).count();
        let tail = &bare[digits..];
        let form = w.len() - bare.len() <= 4 && (3..=5).contains(&digits) && tail.len() <= 3 && tail.bytes().all(|b| b.is_ascii_lowercase());
        // (A temper's number is none of a grade.)
        let tempered = light && matches!(&w[..w.len() - bare.len()], "t" | "h");
        (form && !tempered).then(|| bare[..digits].to_owned())
    };
    // (`grade 5` of titanium is a digit.)
    let graded = |i: usize| i > 0 && said[i - 1] == "grade" && said[i].len() <= 2 && said[i].bytes().all(|b| b.is_ascii_digit());
    let temper = |w: &str| light && known_temper(w);
    let known = |(i, w): (usize, &&str)| KINDS.contains(w) || NAMES.contains(w) || QUALITIES.contains(w) || GRADES.contains(w) || temper(w) || graded(i) || number(w).is_some();
    if let Some((_, stray)) = said.iter().enumerate().find(|w| !known(*w)) {
        return Some(format!("its material is “{material}”, and “{stray}” is not read here: name one material, by its grade"));
    }
    if let Some(sign) = text.chars().find(|c| !(c.is_alphanumeric() || c.is_ascii_whitespace() || matches!(c, '-' | '.' | '(' | ')' | '+' | '_'))) {
        return Some(format!("its material is “{material}”, and “{sign}” is not read here: name one material, by its grade"));
    }
    let mut numbers: Vec<String> = said.iter().filter_map(|w| number(w)).collect();
    numbers.sort();
    numbers.dedup();
    if numbers.len() > 1 {
        return Some(format!("its material is “{material}”, of two grades, {} and {}: say which", numbers[0], numbers[1]));
    }
    let tempers: Vec<&str> = said.iter().copied().filter(|w| temper(w)).collect();
    if let Some(other) = tempers.iter().find(|t| !one_temper(t, tempers[0])) {
        return Some(format!("its material is “{material}”, of two tempers, {} and {}: say which", tempers[0].to_uppercase(), other.to_uppercase()));
    }
    alloy_without_temper(material).filter(|_| super::custom::library_temper(material).is_none()).map(|alloy| format!("the temper of its {alloy} is not said"))
}

fn has_word(text: &str, word: &str) -> bool {
    ascii_words(text).any(|w| w.eq_ignore_ascii_case(word))
}

/// One clause of a note: its words, and its sizes in mm.
struct Clause {
    words: Vec<String>,
    sizes: Vec<f64>,
}

impl Clause {
    fn of(clause: &str) -> Self {
        // `110x80x68` and `8mm` come apart; `6061-T6` and `R0.039` stay whole.
        let spaced = clause.replace(['×', '='], " x ").replace('"', " in ");
        let mut words: Vec<String> = Vec::new();
        for word in spaced.split_whitespace().filter(|w| !matches!(*w, "-" | "–" | "—")) {
            let number = |s: &str| s.starts_with(|c: char| c.is_ascii_digit());
            let parts: Vec<&str> = word.split(['x', 'X']).collect();
            if parts.len() > 1 && parts.iter().all(|p| number(p)) {
                words.extend(parts.join(" x ").split(' ').map(str::to_owned));
            } else {
                words.push(word.to_owned());
            }
        }
        let split: Vec<String> = words
            .iter()
            .flat_map(|w| {
                let w = w.to_ascii_lowercase();
                let unit = ["mm", "in"].into_iter().find(|u| w.strip_suffix(u).is_some_and(|n| length(n).is_some()));
                unit.map_or_else(|| vec![w.clone()], |u| vec![w[..w.len() - 2].to_owned(), u.to_owned()])
            })
            .collect();
        let (mut words, mut sizes, mut at) = (Vec::new(), Vec::new(), 0);
        while at < split.len() {
            // A run of sizes, `110 x 80 x 68 mm`, has one unit, and is in mm when none is said.
            let mut run = Vec::new();
            let mut k = at;
            while let Some(n) = split.get(k).and_then(|w| length(w)) {
                run.push(n);
                k += 1;
                if split.get(k).is_some_and(|w| w == "x") && split.get(k + 1).is_some_and(|w| length(w).is_some()) {
                    k += 1;
                } else {
                    break;
                }
            }
            let unit = split.get(k).and_then(|w| match w.as_str() {
                "mm" => Some(1.0),
                "in" | "inch" => Some(25.4),
                _ => None,
            });
            if !run.is_empty() && (unit.is_some() || run.len() > 1) {
                sizes.extend(run.iter().map(|n| n * unit.unwrap_or(1.0)));
                at = k + usize::from(unit.is_some());
            } else {
                words.push(split[at].clone());
                at += 1;
            }
        }
        sizes.sort_by(f64::total_cmp);
        Self { words, sizes }
    }

    fn said_of(&self, part: &MachinedPart, stock: &str) -> bool {
        let sheet = part.process.is_sheet_or_laser();
        if self.words.is_empty() && self.sizes.is_empty() {
            return false;
        }
        if !sheet && finish(self).is_some() {
            return true;
        }
        if sheet && let Some(bends) = self.of_bends(part) {
            return bends;
        }
        self.words.iter().all(|w| Self::names_stock(w, stock, part.process)) && self.sizes_fit(part, sheet)
    }

    /// A word of the material, of its temper, or of stock in general.
    fn names_stock(word: &str, stock: &str, process: FabProcess) -> bool {
        let of_stock = |w: &str| {
            STOCK.contains(&w)
                || has_word(stock, w)
                || (aluminum(stock) || sheet_tempers(stock).next().is_some()) && ["aluminum", "aluminium", "al"].contains(&w)
                || w.strip_prefix("al").is_some_and(|alloy| alloy.len() == 4 && has_word(stock, alloy))
                // (T651 of a T6 part is the same strength.)
                || sheet_tempers(w).next().is_some() && sheet_tempers(stock).any(|t| one_temper(t, w))
                // Whose sheet it is, on a part that this shop is asked to quote.
                || process.is_sheet_or_laser() && w == "osh"
        };
        words(word).is_some_and(|all| all.iter().all(|w| of_stock(w)))
    }

    /// `None` of a clause that is not of bends. A sheet's own model says how many there are, how far each turns, and round what.
    fn of_bends(&self, part: &MachinedPart) -> Option<bool> {
        let same = |a: f64, b: f64| (a - b).abs() <= SAME_MM;
        let words: Vec<&str> = self.words.iter().map(String::as_str).collect();
        let radius = |r: f64| !part.bends.is_empty() && part.bends.iter().all(|b| same(b[1], r));
        let count = |w: &str| ["no", "one", "two", "three", "four", "five", "six"].iter().position(|n| *n == w).or_else(|| w.parse().ok());
        match (words.as_slice(), self.sizes.as_slice()) {
            (["flat"], []) => Some(part.is_flat_sheet_part()),
            (["inside", "radius"] | ["inside", "bend", "radius"], &[r]) => Some(radius(r)),
            // `R0.039 in`
            ([r], []) if r.starts_with('r') && length(&r[1..]).is_some() => Some(false),
            ([r, "in"], []) if r.starts_with('r') => Some(length(&r[1..]).is_some_and(|r| radius(r * 25.4))),
            ([r, "mm"], []) if r.starts_with('r') => Some(length(&r[1..]).is_some_and(radius)),
            ([n, turn, "degree", "bend" | "bends"], []) => {
                Some(count(n) == part.bend_count && length(turn).is_some_and(|t| part.bends.len() == part.bend_count.unwrap_or(0) && part.bends.iter().all(|b| same(b[0], t))))
            }
            _ => None,
        }
    }

    /// The sheet is as thick as the note says, or the part fits in the stock that it names.
    fn sizes_fit(&self, part: &MachinedPart, sheet: bool) -> bool {
        if sheet {
            return match (self.sizes.as_slice(), part.quote_sheet_thickness_mm()) {
                ([], _) => true,
                (&[t], Some(own)) => (t - own).abs() <= SAME_MM,
                _ => false,
            };
        }
        let mut own = part.envelope_mm;
        own.sort_by(f64::total_cmp);
        let of_stock = self.words.iter().any(|w| ["plate", "sheet", "bar", "block", "billet", "stock"].contains(&w.as_str()));
        self.sizes.len() <= 3 && (self.sizes.is_empty() || of_stock) && self.sizes.iter().zip(own).all(|(stock, part)| *stock >= part - SAME_MM)
    }
}

/// `0.063`, `8` or `1/8`.
fn length(word: &str) -> Option<f64> {
    let plain = |s: &str| (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit() || b == b'.')).then(|| s.parse::<f64>().ok()).flatten();
    match word.split_once('/') {
        Some((a, b)) => Some(plain(a)? / plain(b).filter(|b| *b > 0.0)?),
        None => plain(word),
    }
}
