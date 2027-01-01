//! Raw stock: the sheet, bar, or billet a part declares, and the blank it is cut from.

use super::words::{has_any, tokens};
use super::{STOCK_FIT_MM, TURN_LENGTH_ALLOWANCE_MM};

/// Common sheet and plate thicknesses (mm), metric and inch (0.040, 0.050, 0.080, 0.090, 0.100 in gauges too).
const STANDARD_THICKNESS_MM: &[f64] = &[
    0.5, 0.8, 1.0, 1.016, 1.2, 1.27, 1.5, 1.6, 2.0, 2.032, 2.286, 2.5, 2.54, 3.0, 3.175, 4.0, 4.763, 5.0, 6.0, 6.35, 8.0, 9.525, 10.0, 12.0, 12.7, 15.0, 15.875, 19.05, 20.0, 25.0,
    25.4, 30.0, 31.75, 38.1, 40.0, 50.0, 50.8,
];

/// Stock a part declares (`attr thickness`, or a size in `attr stock`), in mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Declared {
    Sheet(f64),
    /// A bar's cross-section; it is cut to length.
    Bar([f64; 2]),
    Billet([f64; 3]),
}

impl std::fmt::Display for Declared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Declared::Sheet(t) => write!(f, "{t} mm sheet"),
            Declared::Bar([a, b]) => write!(f, "{a} × {b} mm bar"),
            Declared::Billet([a, b, c]) => write!(f, "{a} × {b} × {c} mm billet"),
        }
    }
}

/// Stock forms whose envelope is not their size (`1.5 x 1.5 x 1/8 in angle` has a 1/8 in wall).
const PROFILE_WORDS: &[&str] = &["angle", "channel", "tube", "tubing", "pipe", "hex", "round", "rod", "extrusion", "beam", "rail"];
const SHEET_WORDS: &[&str] = &["sheet", "plate"];
const BAR_WORDS: &[&str] = &["bar", "flat", "strip", "square", "billet", "block", "blank"];

/// The stock `attr thickness` (a sheet) or `attr stock` declares: the note's first size with a unit,
/// read by the form it names (`3.2 mm 5052-H32 sheet`, `14 × 14 mm 6061-T6 bar`,
/// `6061-T6 bar, 70.5 × 12.5 × 8 mm`). Profiles (angle, tube, hex, round...) declare none.
pub(super) fn declared_stock(stock: Option<&str>, thickness_mm: Option<f64>) -> Option<Declared> {
    if let Some(t) = thickness_mm {
        return Some(Declared::Sheet(round_to(t, 3)));
    }
    let toks = tokens(stock?);
    let names = |words: &[&str]| has_any(&toks, words).is_some();
    if names(PROFILE_WORDS) {
        return None;
    }
    match first_size(stock?)?[..] {
        [t] if names(SHEET_WORDS) => Some(Declared::Sheet(t)),
        [a, b] if names(BAR_WORDS) => Some(Declared::Bar([a, b])),
        [a, b, c] if names(BAR_WORDS) || names(SHEET_WORDS) => Some(Declared::Billet([a, b, c])),
        _ => None,
    }
}

/// The first size with a unit in `text`, in mm: `3.2 mm`, `0.080in`, `1/2 in`, `14x14 mm`,
/// `70.5 × 12.5 × 8 mm`, `1.5 x 1.5 x 1/8"`.
fn first_size(text: &str) -> Option<Vec<f64>> {
    let mut spaced = String::new();
    let num = |c: char| c.is_ascii_digit() || c == '.';
    let mut prev = ' ';
    for c in text.to_ascii_lowercase().chars() {
        match c {
            '×' | '*' => spaced.push_str(" x "),
            '"' | '″' => spaced.push_str(" in "),
            ',' | ';' | '(' | ')' => spaced.push_str(" , "),
            // Unglue `14x14mm` into `14 x 14 mm`.
            c if (num(prev) && c.is_ascii_alphabetic()) || (prev == 'x' && num(c)) => {
                spaced.push(' ');
                spaced.push(c);
            }
            c => spaced.push(c),
        }
        prev = c;
    }
    let number = |w: &str| -> Option<f64> {
        if !w.chars().all(|c| num(c) || c == '/') {
            return None;
        }
        let v = match w.split_once('/') {
            Some((a, b)) => a.parse::<f64>().ok()? / b.parse::<f64>().ok()?,
            None => w.parse().ok()?,
        };
        (v.is_finite() && v > 0.0).then_some(v)
    };
    let unit = |w: &str| match w {
        "mm" => Some(1.0),
        "cm" => Some(10.0),
        "in" | "in." | "inch" | "inches" => Some(25.4),
        _ => None,
    };
    let words: Vec<&str> = spaced.split_whitespace().collect();
    let mut i = 0;
    while i < words.len() {
        let mut dims = Vec::new();
        while let Some(v) = words.get(i).and_then(|w| number(w)) {
            dims.push(v);
            i += 1;
            if words.get(i) == Some(&"x") && words.get(i + 1).and_then(|w| number(w)).is_some() {
                i += 1;
            } else {
                break;
            }
        }
        if let (false, Some(scale)) = (dims.is_empty(), words.get(i).and_then(|w| unit(w))) {
            return Some(dims.iter().map(|d| round_to(d * scale, 3)).collect());
        }
        i += usize::from(dims.is_empty());
    }
    None
}

/// Whether stock of ascending sides `have` holds a part of ascending sides `need`.
fn holds(have: &[f64], need: &[f64]) -> bool {
    have.iter().zip(need).all(|(h, n)| h + STOCK_FIT_MM >= *n)
}

/// `sides` laid along `e`'s axes by rank: `sides[0]` on its smallest axis, `sides[2]` on its largest.
fn along(e: [f64; 3], sides: [f64; 3]) -> [f64; 3] {
    let mut order = [0, 1, 2];
    order.sort_by(|&a, &b| e[a].total_cmp(&e[b]));
    let mut r = [0.0; 3];
    for (rank, axis) in order.into_iter().enumerate() {
        r[axis] = sides[rank];
    }
    r
}

/// Raw stock cut from a declared size that holds the part of envelope `e`: the sheet thickness on
/// its thinnest axis with `margin` on the others, the bar section cut `TURN_LENGTH_ALLOWANCE_MM`
/// over the shortest length it fits, or the billet itself.
pub(super) fn declared_blank(d: Declared, e: [f64; 3], margin: f64) -> Option<[f64; 3]> {
    let dims = sorted(e);
    match d {
        Declared::Sheet(t) => holds(&[t], &dims[..1]).then(|| along(e, [t, dims[1] + margin, dims[2] + margin])),
        Declared::Bar([a, b]) => {
            let s = [a.min(b), a.max(b)];
            (0..3).find_map(|l| {
                let rest: Vec<f64> = (0..3).filter(|&k| k != l).map(|k| dims[k]).collect();
                holds(&s, &rest).then(|| {
                    let mut section = s.into_iter();
                    along(e, std::array::from_fn(|k| if k == l { dims[k] + TURN_LENGTH_ALLOWANCE_MM } else { section.next().unwrap_or_default() }))
                })
            })
        }
        Declared::Billet(s) => {
            let s = sorted(s);
            holds(&s, &dims).then(|| along(e, s))
        }
    }
}

pub(super) fn sorted(e: [f64; 3]) -> [f64; 3] {
    let mut s = e;
    s.sort_by(f64::total_cmp);
    s
}

pub(super) fn next_standard_thickness(t: f64) -> f64 {
    STANDARD_THICKNESS_MM.iter().copied().find(|&s| s + 1e-6 >= t).unwrap_or(t.ceil())
}

pub(super) fn round_to(x: f64, places: i32) -> f64 {
    let k = 10f64.powi(places);
    (x * k).round() / k
}

fn close(a: f64, b: f64, rel: f64) -> bool {
    a > 0.0 && b > 0.0 && (a - b).abs() <= rel * a.max(b)
}

/// The two near-equal dimensions (diameter) and the distinct one (length), if any pair is within 5 %.
pub(super) fn round_section(e: [f64; 3]) -> Option<(f64, f64)> {
    let [a, b, c] = e;
    for (d1, d2, l) in [(a, b, c), (a, c, b), (b, c, a)] {
        if close(d1, d2, 0.05) && !close(d1, l, 0.05) {
            return Some((d1.max(d2), l));
        }
    }
    None
}
