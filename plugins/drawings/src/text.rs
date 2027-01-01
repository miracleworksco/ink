//! Single-stroke technical lettering, drawn here so a sheet's text measures and reads the same in
//! every viewer and needs no font: capitals ten units tall, strokes a tenth of the height, in the
//! manner of ISO 3098 type B. Original glyphs; lower case is lettered as capitals, but where its case is its
//! meaning: a shaft's fit (`h6`, where `H6` is a hole's) and ISO 2768's class (`-m`).

use crate::geom::P;

/// The space between letters' strokes, in glyph units (capitals are 10 tall): two strokes' width clear.
const GAP: f64 = 3.3;

/// What a character with no letter here is drawn as.
const BOX: &str = "M0 0 L5 0 L5 10 L0 10 L0 0";

/// A stroke is a tenth of a letter's height, and that height is measured over it: its middle runs a
/// twentieth in from each edge.
const PEN: f64 = 0.1;

/// A glyph's width and its strokes: `M x y`, `L x y`, `Q cx cy x y` in units, y up from the baseline.
fn glyph(c: char) -> (f64, &'static str) {
    match c {
        ' ' => (3.0, ""),
        '0' => (6.0, "M3 0 Q0 0 0 3 L0 7 Q0 10 3 10 Q6 10 6 7 L6 3 Q6 0 3 0"),
        '1' => (6.0, "M1.5 8 L4 10 L4 0"),
        '2' => (6.0, "M0 7.5 Q0 10 3 10 Q6 10 6 7.5 Q6 5.6 4 4 L0 0 L6 0"),
        '3' => (6.0, "M0 8.2 Q0.6 10 3 10 Q5.8 10 5.8 7.7 Q5.8 5.4 2.6 5.4 Q6 5.4 6 2.7 Q6 0 3 0 Q0.6 0 0 1.8"),
        '4' => (6.0, "M4.4 0 L4.4 10 L0 3 L6 3"),
        '5' => (6.0, "M5.5 10 L0.8 10 L0.4 5.6 Q1.6 6.4 3 6.4 Q6 6.4 6 3.2 Q6 0 3 0 Q0.6 0 0 1.8"),
        '6' => (6.0, "M5.6 8.6 Q4.9 10 3.2 10 Q0 10 0 6.4 L0 3 Q0 0 3 0 Q6 0 6 3 Q6 6 3 6 Q0.5 6 0 4.2"),
        '7' => (6.0, "M0 10 L6 10 L2.4 0"),
        '8' => (6.0, "M3 5.4 Q0.5 5.4 0.5 7.7 Q0.5 10 3 10 Q5.5 10 5.5 7.7 Q5.5 5.4 3 5.4 Q0 5.4 0 2.7 Q0 0 3 0 Q6 0 6 2.7 Q6 5.4 3 5.4"),
        '9' => (6.0, "M0.4 1.4 Q1.1 0 2.8 0 Q6 0 6 3.6 L6 7 Q6 10 3 10 Q0 10 0 7 Q0 4 3 4 Q5.5 4 6 5.8"),
        'A' => (7.0, "M0 0 L3.5 10 L7 0 M1.2 3.4 L5.8 3.4"),
        'B' => (6.0, "M0 0 L0 10 L3.2 10 Q5.6 10 5.6 7.7 Q5.6 5.4 3.2 5.4 L0 5.4 M3.2 5.4 Q6 5.4 6 2.7 Q6 0 3.2 0 L0 0"),
        'C' => (6.0, "M6 8 Q5.4 10 3.2 10 Q0 10 0 6.5 L0 3.5 Q0 0 3.2 0 Q5.4 0 6 2"),
        'D' => (6.0, "M0 0 L0 10 L2.6 10 Q6 10 6 6.5 L6 3.5 Q6 0 2.6 0 L0 0"),
        'E' => (5.5, "M5.5 10 L0 10 L0 0 L5.5 0 M0 5.3 L4.2 5.3"),
        'F' => (5.5, "M5.5 10 L0 10 L0 0 M0 5.3 L4.2 5.3"),
        'G' => (6.2, "M6 8 Q5.4 10 3.2 10 Q0 10 0 6.5 L0 3.5 Q0 0 3.2 0 Q6.2 0 6.2 3 L6.2 4.6 L3.4 4.6"),
        'H' => (6.0, "M0 0 L0 10 M6 0 L6 10 M0 5.3 L6 5.3"),
        'I' => (0.0, "M0 0 L0 10"),
        'J' => (4.5, "M4.5 10 L4.5 2.6 Q4.5 0 2.2 0 Q0.4 0 0 1.8"),
        'K' => (6.0, "M0 0 L0 10 M6 10 L0 4 M2.2 6.2 L6 0"),
        'L' => (5.0, "M0 10 L0 0 L5 0"),
        'M' => (8.0, "M0 0 L0 10 L4 3 L8 10 L8 0"),
        'N' => (6.5, "M0 0 L0 10 L6.5 0 L6.5 10"),
        'O' => (6.4, "M3.2 0 Q0 0 0 3.5 L0 6.5 Q0 10 3.2 10 Q6.4 10 6.4 6.5 L6.4 3.5 Q6.4 0 3.2 0"),
        'P' => (6.0, "M0 0 L0 10 L3.2 10 Q6 10 6 7.4 Q6 4.8 3.2 4.8 L0 4.8"),
        'Q' => (6.4, "M3.2 0 Q0 0 0 3.5 L0 6.5 Q0 10 3.2 10 Q6.4 10 6.4 6.5 L6.4 3.5 Q6.4 0 3.2 0 M4 2.4 L6.8 -0.6"),
        'R' => (6.0, "M0 0 L0 10 L3.2 10 Q6 10 6 7.4 Q6 4.8 3.2 4.8 L0 4.8 M3.2 4.8 L6 0"),
        'S' => (6.0, "M5.8 8.2 Q5.2 10 3 10 Q0.3 10 0.3 7.6 Q0.3 5.7 3 5.2 Q6 4.6 6 2.5 Q6 0 3 0 Q0.6 0 0 1.8"),
        'T' => (6.0, "M0 10 L6 10 M3 10 L3 0"),
        'U' => (6.0, "M0 10 L0 3.2 Q0 0 3 0 Q6 0 6 3.2 L6 10"),
        'V' => (7.0, "M0 10 L3.5 0 L7 10"),
        'W' => (9.0, "M0 10 L2.2 0 L4.5 7 L6.8 0 L9 10"),
        'X' => (6.4, "M0 0 L6.4 10 M0 10 L6.4 0"),
        'Y' => (6.6, "M0 10 L3.3 4.8 L6.6 10 M3.3 4.8 L3.3 0"),
        'Z' => (6.0, "M0 10 L6 10 L0 0 L6 0"),
        // The small letters a fit is named by.
        'a' => (4.6, "M4.6 7 L4.6 0 M4.6 5.2 Q4.2 7 2.3 7 Q0 7 0 3.5 Q0 0 2.3 0 Q4.2 0 4.6 1.8"),
        'b' => (4.6, "M0 10 L0 0 M0 5.2 Q0.4 7 2.3 7 Q4.6 7 4.6 3.5 Q4.6 0 2.3 0 Q0.4 0 0 1.8"),
        'c' => (4.4, "M4.4 5.6 Q3.8 7 2.3 7 Q0 7 0 3.5 Q0 0 2.3 0 Q3.8 0 4.4 1.4"),
        'd' => (4.6, "M4.6 10 L4.6 0 M4.6 5.2 Q4.2 7 2.3 7 Q0 7 0 3.5 Q0 0 2.3 0 Q4.2 0 4.6 1.8"),
        'e' => (4.6, "M0 3.6 L4.6 3.6 Q4.6 7 2.3 7 Q0 7 0 3.5 Q0 0 2.4 0 Q3.8 0 4.4 1.3"),
        'f' => (3.6, "M3.6 9.6 Q1.4 10.6 1.4 8 L1.4 0 M0 6.6 L3.2 6.6"),
        'g' => (4.6, "M4.6 7 L4.6 -1 Q4.6 -3 2.3 -3 Q0.8 -3 0.2 -2 M4.6 5.2 Q4.2 7 2.3 7 Q0 7 0 3.5 Q0 0 2.3 0 Q4.2 0 4.6 1.8"),
        'h' => (4.6, "M0 10 L0 0 M0 4.6 Q0.4 7 2.5 7 Q4.6 7 4.6 4.6 L4.6 0"),
        'j' => (2.2, "M2.2 7 L2.2 -1.4 Q2.2 -3 0 -3 M2.2 9.2 L2.2 9.8"),
        'k' => (4.4, "M0 10 L0 0 M4.2 7 L0 2.8 M1.6 4.4 L4.4 0"),
        'm' => (7.4, "M0 7 L0 0 M0 4.6 Q0.3 7 2 7 Q3.7 7 3.7 4.6 L3.7 0 M3.7 4.6 Q4 7 5.7 7 Q7.4 7 7.4 4.6 L7.4 0"),
        'n' => (4.6, "M0 7 L0 0 M0 4.6 Q0.4 7 2.5 7 Q4.6 7 4.6 4.6 L4.6 0"),
        'p' => (4.6, "M0 7 L0 -3 M0 5.2 Q0.4 7 2.3 7 Q4.6 7 4.6 3.5 Q4.6 0 2.3 0 Q0.4 0 0 1.8"),
        'r' => (3.2, "M0 7 L0 0 M0 4.4 Q0.4 7 3.2 6.8"),
        's' => (4.2, "M4 5.8 Q3.6 7 2.1 7 Q0.2 7 0.2 5.3 Q0.2 4 2.1 3.6 Q4.2 3.1 4.2 1.7 Q4.2 0 2.1 0 Q0.5 0 0 1.3"),
        't' => (3.4, "M1.4 9.4 L1.4 1.8 Q1.4 -0.4 3.4 0.4 M0 6.6 L3.2 6.6"),
        'u' => (4.6, "M0 7 L0 2.4 Q0 0 2.1 0 Q4.2 0 4.6 2.4 M4.6 7 L4.6 0"),
        'v' => (4.8, "M0 7 L2.4 0 L4.8 7"),
        'x' => (4.6, "M0 0 L4.6 7 M0 7 L4.6 0"),
        'y' => (4.8, "M0 7 L2.4 0 M4.8 7 L1.4 -3"),
        'z' => (4.2, "M0 7 L4.2 7 L0 0 L4.2 0"),
        '.' => (0.6, "M0.3 0 L0.3 0.5"),
        ',' => (1.0, "M0.8 0.6 L0.8 0 L0.2 -1.5"),
        ':' => (0.6, "M0.3 0.2 L0.3 0.7 M0.3 5.2 L0.3 5.7"),
        ';' => (1.0, "M0.8 0.6 L0.8 0 L0.2 -1.5 M0.8 5.2 L0.8 5.7"),
        '-' => (4.0, "M0 4.4 L4 4.4"),
        '+' => (5.0, "M0 4.5 L5 4.5 M2.5 2 L2.5 7"),
        '/' => (4.5, "M0 -0.6 L4.5 10.6"),
        '(' => (2.2, "M2.2 11 Q0 8 0 5 Q0 2 2.2 -1"),
        ')' => (2.2, "M0 11 Q2.2 8 2.2 5 Q2.2 2 0 -1"),
        '[' => (2.0, "M2 11 L0 11 L0 -1 L2 -1"),
        ']' => (2.0, "M0 11 L2 11 L2 -1 L0 -1"),
        '=' => (5.0, "M0 3.2 L5 3.2 M0 5.8 L5 5.8"),
        '<' => (5.0, "M5 7.4 L0 4.5 L5 1.6"),
        '>' => (5.0, "M0 7.4 L5 4.5 L0 1.6"),
        '_' => (6.0, "M0 -1 L6 -1"),
        '\'' => (0.4, "M0.2 10 L0.2 7.6"),
        '"' => (2.2, "M0.2 10 L0.2 7.6 M2 10 L2 7.6"),
        '%' => (7.0, "M0.4 0 L6.6 10 M1.5 7 Q0 7 0 8.5 Q0 10 1.5 10 Q3 10 3 8.5 Q3 7 1.5 7 M5.5 0 Q4 0 4 1.5 Q4 3 5.5 3 Q7 3 7 1.5 Q7 0 5.5 0"),
        '#' => (6.0, "M1.8 0.5 L2.8 9.5 M3.8 0.5 L4.8 9.5 M0 3.3 L6 3.3 M0.4 6.7 L6.4 6.7"),
        '&' => (6.6, "M6.6 0 L1.6 7.2 Q0.8 10 2.8 10 Q4.8 10 4.4 7.6 Q3.8 6 1.2 4.6 Q-0.6 3 0.4 1.2 Q1.4 0 3 0 Q5.4 0.2 6.4 4"),
        '*' => (4.6, "M0 2.8 L4.6 7.4 M0 7.4 L4.6 2.8 M2.3 2.2 L2.3 8"),
        // Times, degree, diameter, plus or minus.
        '\u{d7}' => (4.6, "M0 2.2 L4.6 6.8 M0 6.8 L4.6 2.2"),
        '\u{b0}' => (2.6, "M1.3 7.4 Q0 7.4 0 8.7 Q0 10 1.3 10 Q2.6 10 2.6 8.7 Q2.6 7.4 1.3 7.4"),
        '\u{d8}' | '\u{2300}' => (7.0, "M3.5 1.4 Q0.2 1.4 0.2 5 Q0.2 8.6 3.5 8.6 Q6.8 8.6 6.8 5 Q6.8 1.4 3.5 1.4 M0.6 -0.2 L6.4 10.2"),
        '\u{b1}' => (5.0, "M0 5.6 L5 5.6 M2.5 3.2 L2.5 8 M0 0.8 L5 0.8"),
        // Squared, cubed.
        '\u{b2}' => (2.8, "M0 8.6 Q0 10 1.4 10 Q2.8 10 2.8 8.7 Q2.8 7.9 1.8 7.1 L0 5.4 L2.8 5.4"),
        '\u{b3}' => (2.8, "M0 9.2 Q0.4 10 1.4 10 Q2.7 10 2.7 8.9 Q2.7 7.8 1.2 7.8 Q2.8 7.8 2.8 6.6 Q2.8 5.4 1.4 5.4 Q0.4 5.4 0 6.2"),
        // Counterbore, countersink, depth.
        '\u{2334}' => (10.0, "M0 5 L0 0 L10 0 L10 5"),
        '\u{2335}' => (6.6, "M0 9.6 L3.3 0.4 L6.6 9.6"),
        '\u{21a7}' => (5.0, "M0 9.4 L5 9.4 M2.5 9.4 L2.5 0.4 M0.7 3.4 L2.5 0.4 L4.3 3.4"),
        // Its letter; `strokes` adds the mark.
        c => accented(c).map_or((5.0, BOX), |(letter, _)| glyph(letter)),
    }
}

/// The text in capitals, but for the small letters that say something else as capitals: a fit (one or two of them
/// standing before a grade: `28 h6`, `js7`) and the linear class of ISO 2768 (`2768-m`, `2768-mK`).
pub fn capitals(text: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let small = |i: usize| c.get(i).is_some_and(|&x| "abcdefghjkmnprstuvxyz".contains(x));
    let digit = |i: usize| c.get(i).is_some_and(char::is_ascii_digit);
    let kept = |i: usize| {
        if !small(i) {
            return false;
        }
        let class = i >= 5 && c[i - 5..i] == ['2', '7', '6', '8', '-'];
        let first = if i > 0 && small(i - 1) { i - 1 } else { i };
        let grade = if small(first + 1) { first + 2 } else { first + 1 };
        let after = if digit(grade + 1) { grade + 2 } else { grade + 1 };
        let alone = (first == 0 || !c[first - 1].is_alphanumeric()) && c.get(after).is_none_or(|x| !x.is_alphanumeric());
        class || alone && digit(grade)
    };
    (0..c.len()).flat_map(|i| if kept(i) { c[i].to_string() } else { c[i].to_uppercase().collect::<String>() }.chars().collect::<Vec<_>>()).collect()
}

/// The width of a line of text whose capitals are `h` tall.
pub fn width(text: &str, h: f64) -> f64 {
    let text = capitals(text);
    let n = text.chars().count();
    let units: f64 = text.chars().map(|c| glyph(c).0).sum::<f64>() + GAP * n.saturating_sub(1) as f64;
    if n == 0 { 0.0 } else { h * (PEN + units * (1.0 - PEN) / 10.0) }
}

/// The strokes of a line of text as polylines on the sheet (y down): its baseline starts at
/// `at` and runs at `angle` degrees counter-clockwise as seen. Curves are flattened finely.
pub fn strokes(text: &str, at: P, h: f64, angle: f64) -> Vec<Vec<P>> {
    let (s, (sin, cos)) = (h * (1.0 - PEN) / 10.0, angle.to_radians().sin_cos());
    // Glyph units (y up) to the sheet (y down), turned about the start.
    let edge = 0.5 * PEN * h;
    let place = |x: f64, y: f64| {
        let (x, y) = (edge + s * x, edge + s * y);
        [at[0] + x * cos - y * sin, at[1] - x * sin - y * cos]
    };
    let mut out = Vec::new();
    let mut x0 = 0.0;
    for c in capitals(text).chars() {
        let (w, path) = glyph(c);
        let mark = accented(c).map(|(_, mark)| mark);
        for (path, x0) in std::iter::once((path, x0)).chain(mark.map(|m| (m, x0 + 0.5 * w))) {
            // `M3 0` is the letter and its first number: set the letters apart.
            let spaced = path.replace('M', "M ").replace('L', "L ").replace('Q', "Q ");
            let mut tok = spaced.split_ascii_whitespace();
            let num = |tok: &mut std::str::SplitAsciiWhitespace| tok.next().and_then(|t| t.parse::<f64>().ok()).unwrap_or(0.0);
            let (mut run, mut last): (Vec<P>, P) = (Vec::new(), [0.0, 0.0]);
            while let Some(op) = tok.next() {
                match op {
                    "M" => {
                        if run.len() > 1 {
                            out.push(std::mem::take(&mut run));
                        }
                        last = [num(&mut tok), num(&mut tok)];
                        run = vec![place(x0 + last[0], last[1])];
                    }
                    "L" => {
                        last = [num(&mut tok), num(&mut tok)];
                        run.push(place(x0 + last[0], last[1]));
                    }
                    "Q" => {
                        let (c, e) = ([num(&mut tok), num(&mut tok)], [num(&mut tok), num(&mut tok)]);
                        for i in 1..=6 {
                            let t = i as f64 / 6.0;
                            let q = |k: usize| (1.0 - t) * (1.0 - t) * last[k] + 2.0 * t * (1.0 - t) * c[k] + t * t * e[k];
                            run.push(place(x0 + q(0), q(1)));
                        }
                        last = e;
                    }
                    _ => {}
                }
            }
            if run.len() > 1 {
                out.push(run);
            }
        }
        x0 += w + GAP;
    }
    out
}

/// `line` with a comma for each decimal point (ISO 129-1): a point before a figure, after another
/// or after no letter (`.05`).
pub fn decimal_commas(line: &str) -> String {
    let c: Vec<char> = line.chars().collect();
    let decimal = |i: usize| c.get(i + 1).is_some_and(char::is_ascii_digit) && !(i > 0 && c[i - 1].is_alphabetic() && c[i - 1] != '\u{d8}');
    (0..c.len()).map(|i| if c[i] == '.' && decimal(i) { ',' } else { c[i] }).collect()
}

/// `decimal_commas` undone.
pub(crate) fn decimal_points(line: &str) -> String {
    let c: Vec<char> = line.chars().collect();
    (0..c.len()).map(|i| if c[i] == ',' && c.get(i + 1).is_some_and(char::is_ascii_digit) { '.' } else { c[i] }).collect()
}

/// An accented capital as its letter and the mark over (or under) it, in glyph units about the letter's middle.
pub(crate) fn accented(c: char) -> Option<(char, &'static str)> {
    const MARKS: [(&str, &str, &str); 8] = [
        ("\u{c1}\u{c9}\u{cd}\u{d3}\u{da}\u{dd}\u{106}\u{143}\u{15a}\u{179}", "AEIOUYCNSZ", "M-0.6 11.2 L1 13"),
        ("\u{c0}\u{c8}\u{cc}\u{d2}\u{d9}", "AEIOU", "M0.6 11.2 L-1 13"),
        ("\u{c2}\u{ca}\u{ce}\u{d4}\u{db}", "AEIOU", "M-1.4 11.2 L0 13 L1.4 11.2"),
        ("\u{c4}\u{cb}\u{cf}\u{d6}\u{dc}", "AEIOU", "M-1.4 11.8 L-1.4 12.2 M1.4 11.8 L1.4 12.2"),
        ("\u{c3}\u{d1}\u{d5}", "ANO", "M-1.8 11.4 Q-0.9 13.2 0 12.1 Q0.9 11 1.8 12.8"),
        ("\u{c5}", "A", "M0 11 Q-1.1 11 -1.1 12.1 Q-1.1 13.2 0 13.2 Q1.1 13.2 1.1 12.1 Q1.1 11 0 11"),
        ("\u{10c}\u{160}\u{17d}\u{158}\u{11a}", "CSZRE", "M-1.4 13 L0 11.2 L1.4 13"),
        ("\u{c7}\u{15e}", "CS", "M0.2 0 L-0.4 -2.2"),
    ];
    MARKS.iter().find_map(|(from, to, mark)| Some((to.chars().nth(from.chars().position(|f| f == c)?)?, *mark)))
}

/// The first character of `text` there is no letter here for, which would be drawn as a box.
pub(crate) fn unlettered(text: &str) -> Option<char> {
    capitals(text).chars().find(|&c| accented(c).is_none() && glyph(c).1 == BOX)
}

/// A number as a drawing letters it: to at most `places` decimals, trailing zeros dropped.
pub fn number(v: f64, places: usize) -> String {
    let mut s = format!("{v:.places$}");
    if places > 0 {
        s.truncate(s.trim_end_matches('0').trim_end_matches('.').len());
    }
    if s == "-0" { "0".into() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fit_keeps_its_case_and_all_else_is_in_capitals() {
        for (text, want) in [
            ("shaft 12 h6, bore 28 H7", "SHAFT 12 h6, BORE 28 H7"),
            ("12 js6 (g6)", "12 js6 (g6)"),
            ("ISO 2768-mK", "ISO 2768-mK"),
            ("iso 2768-m", "ISO 2768-m"),
            ("Ra 1.6, deburr", "RA 1.6, DEBURR"),
            ("bk-m6 step2 a", "BK-m6 STEP2 A"),
        ] {
            assert_eq!(capitals(text), want);
        }
        assert_ne!(strokes("h6", [0.0, 0.0], 3.5, 0.0), strokes("H6", [0.0, 0.0], 3.5, 0.0));
    }

    #[test]
    fn text_measures_what_it_draws() {
        let text = "4\u{d7} \u{d8}5.5 THRU";
        let w = width(text, 3.5);
        let drawn = strokes(text, [10.0, 20.0], 3.5, 0.0);
        let (lo, hi) = drawn.iter().flatten().fold((f64::INFINITY, f64::NEG_INFINITY), |b, p| (b.0.min(p[0]), b.1.max(p[0])));
        assert!(lo >= 10.0 - 1e-9 && hi <= 10.0 + w + 1e-9, "{lo}..{hi} against {w}");
        assert!(hi > 10.0 + 0.9 * w);
        // Turned a quarter, it runs up the sheet.
        let up = strokes(text, [10.0, 20.0], 3.5, 90.0);
        let top = up.iter().flatten().fold(f64::INFINITY, |b, p| b.min(p[1]));
        assert!((top - (20.0 - w)).abs() < 0.2 * 3.5, "{top}");
    }

    #[test]
    fn letters_are_their_height_over_their_strokes_and_two_strokes_apart() {
        let h = 3.5;
        let ends = |text: &str, k: usize| {
            strokes(text, [0.0; 2], h, 0.0).iter().map(|s| s.iter().map(|p| p[k]).fold((f64::INFINITY, f64::NEG_INFINITY), |b, v| (b.0.min(v), b.1.max(v)))).collect::<Vec<_>>()
        };
        let (top, foot) = ends("H", 1).iter().fold((f64::INFINITY, f64::NEG_INFINITY), |b, r| (b.0.min(r.0), b.1.max(r.1)));
        assert!((foot - top + 0.1 * h - h).abs() < 1e-12 && (foot + 0.05 * h).abs() < 1e-12, "{top}..{foot}");
        let bars = ends("II", 0);
        assert!(bars[1].0 - bars[0].1 - 0.1 * h >= 0.19 * h, "{bars:?}");
        assert_eq!(decimal_commas("4\u{d7} \u{d8}5.5 \u{21a7}0.25. NO. 3"), "4\u{d7} \u{d8}5,5 \u{21a7}0,25. NO. 3");
        assert_eq!(decimal_commas("\u{b1}.05, \u{d8}.05, R.5"), "\u{b1},05, \u{d8},05, R.5");
        assert_eq!(decimal_points(&decimal_commas("\u{d8}5.5 +0.05/0, 3 PLACES")), "\u{d8}5.5 +0.05/0, 3 PLACES");
    }

    #[test]
    fn a_name_keeps_its_accents_and_its_ampersand() {
        assert_eq!(unlettered("J\u{f6}rg M\u{fc}ller & S\u{f8}n, \u{17d}i\u{17e}ka"), None);
        assert_eq!(unlettered("\u{56fe}\u{7eb8}"), Some('\u{56fe}'));
        assert_ne!(strokes("&", [0.0; 2], 3.5, 0.0), strokes("+", [0.0; 2], 3.5, 0.0));
        assert_eq!(strokes("\u{d6}", [0.0; 2], 3.5, 0.0).len(), strokes("O", [0.0; 2], 3.5, 0.0).len() + 2);
        assert_eq!(width("\u{d6}", 3.5), width("O", 3.5));
    }

    #[test]
    fn numbers_drop_trailing_zeros() {
        assert_eq!(number(5.5, 2), "5.5");
        assert_eq!(number(10.0, 2), "10");
        assert_eq!(number(2.7499999, 2), "2.75");
        assert_eq!(number(-0.0001, 2), "0");
    }
}
