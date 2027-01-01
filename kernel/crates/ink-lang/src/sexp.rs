use crate::units::{self, Quantity, Unit};
use ink_core::exact::{Exact, Fraction, Ratio};
use std::fmt;
use std::sync::Arc;

ink_core::saved! {
#[derive(Clone, Debug)]
pub struct Literal {
    pub exact: Exact,
    pub digits: Option<Arc<str>>,
    pub decimal: Option<Arc<Fraction>>,
}
}

ink_core::saved! {
#[derive(Clone, Debug)]
pub enum SK {
    Num(f64, Option<Written>, Option<Literal>),
    Sym(String),
    Str(String),
    List(std::sync::Arc<[Sexp]>),
    BuiltIn(String),
    For(std::sync::Arc<[LoopBinding]>),
}
}

ink_core::saved! {
#[derive(Clone, Debug)]
pub struct LoopBinding {
    pub(super) name: String,
    pub(super) value: Sexp,
    pub(super) text: String,
}
}

ink_core::saved! {
#[derive(Clone, Debug)]
pub enum Written {
    Here(&'static Unit, f64),
    From(Box<units::Said>),
}
}

ink_core::saved! {
#[derive(Clone, Debug)]
pub struct Sexp {
    pub k: SK,
    pub line: u32,
    pub col: u32,
    /// Of a form a loop or a let made: the params read at load to make it (`load_reads`).
    pub(crate) reads: crate::load_reads::ReadSet,
}
}

impl Sexp {
    /// A form written by the kernel or a package, at `line` and `col`.
    pub fn new(k: SK, line: u32, col: u32) -> Sexp {
        Sexp { k, line, col, reads: None }
    }

    pub fn sym(&self) -> Option<&str> {
        match &self.k {
            SK::Sym(s) => Some(s),
            SK::For(_) => Some("for"),
            _ => None,
        }
    }
    pub fn list(&self) -> Option<&[Sexp]> {
        match &self.k {
            SK::List(v) => Some(v),
            _ => None,
        }
    }
    pub fn head_args(&self) -> Option<(&str, &[Sexp])> {
        Some(match self.list()?.split_first() {
            Some((h, rest)) => (h.sym().unwrap_or(""), rest),
            None => ("", &[]),
        })
    }

    pub fn num(&self) -> Option<f64> {
        match self.k {
            SK::Num(v, ..) => Some(v),
            _ => None,
        }
    }
    pub fn to_json(&self) -> serde_json::Value {
        match &self.k {
            SK::Num(v, ..) => serde_json::json!(v),
            SK::Sym(s) | SK::Str(s) | SK::BuiltIn(s) => serde_json::json!(s),
            SK::For(_) => serde_json::json!("for"),
            SK::List(v) => serde_json::Value::Array(v.iter().map(|e| e.to_json()).collect()),
        }
    }
}

impl fmt::Display for Sexp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.k {
            SK::Num(_, None, Some(Literal { digits: Some(d), .. })) => f.write_str(d),
            SK::Num(_, Some(Written::Here(u, _)), Some(Literal { digits: Some(d), .. })) => write!(f, "{d}{}", u.name),
            SK::Num(v, None, _) => write!(f, "{v}"),
            SK::Num(_, Some(Written::Here(u, w)), _) => write!(f, "{w}{}", u.name),
            SK::Num(v, Some(Written::From(s)), _) => write!(f, "{}{}", units::to(*v, s.unit), s.unit.name),
            SK::Sym(s) | SK::BuiltIn(s) => write!(f, "{s}"),
            SK::Str(s) => write!(f, "{s:?}"),
            SK::For(_) => write!(f, "for"),
            SK::List(v) => {
                write!(f, "(")?;
                for (i, e) in v.iter().enumerate() {
                    if i > 0 {
                        write!(f, " ")?;
                    }
                    write!(f, "{e}")?;
                }
                write!(f, ")")
            }
        }
    }
}

#[derive(Debug)]
pub struct ParseError {
    pub msg: String,
    pub line: u32,
    pub col: u32,
}

// Bounds later recursive passes and recursive Drop of the parsed tree.
pub const MAX_NESTING: usize = 512;

pub fn parse(src: &str) -> Result<Vec<Sexp>, ParseError> {
    forms(src).collect()
}

/// A project snapshot may end in an unfinished edit. Keep the complete forms before it.
pub(crate) fn forms(src: &str) -> impl Iterator<Item = Result<Sexp, ParseError>> + '_ {
    let mut p = Reader { src, i: 0, line: 1, col: 1, depth: 0 };
    std::iter::from_fn(move || {
        let first = p.skip_ws()?;
        let form = p.expr(first);
        if form.is_err() {
            p.i = src.len();
        }
        Some(form)
    })
}

struct Reader<'a> {
    src: &'a str,
    i: usize,
    line: u32,
    col: u32,
    depth: usize,
}

impl<'a> Reader<'a> {
    #[inline(always)]
    fn bump(&mut self) -> Option<char> {
        let b = *self.src.as_bytes().get(self.i)?;
        if b < 0x80 {
            self.i += 1;
            if b == b'\n' {
                self.line += 1;
                self.col = 1;
            } else {
                self.col += 1;
            }
            Some(b as char)
        } else {
            let ch = self.src[self.i..].chars().next()?;
            self.i += ch.len_utf8();
            self.col += 1;
            Some(ch)
        }
    }

    #[inline]
    fn skip_ws(&mut self) -> Option<u8> {
        let bytes = self.src.as_bytes();
        while self.i < bytes.len() {
            let b = bytes[self.i];
            if b == b';' {
                // The newline resets the column. At EOF there is no next token.
                let rest = &self.src[self.i..];
                self.i += rest.find('\n').unwrap_or(rest.len());
            } else if b == b'\n' {
                self.i += 1;
                self.line += 1;
                self.col = 1;
            } else if matches!(b, b' ' | b'\t' | b'\r' | 0x0b | 0x0c) {
                self.i += 1;
                self.col += 1;
            } else if b >= 0x80 {
                let ch = self.src[self.i..].chars().next().unwrap();
                if ch.is_whitespace() {
                    self.i += ch.len_utf8();
                    self.col += 1;
                } else {
                    return Some(b);
                }
            } else {
                return Some(b);
            }
        }
        None
    }

    fn err(&self, msg: impl Into<String>, line: u32, col: u32) -> ParseError {
        ParseError { msg: msg.into(), line, col }
    }

    fn expr(&mut self, first: u8) -> Result<Sexp, ParseError> {
        let (line, col) = (self.line, self.col);
        match first {
            b'(' => {
                if self.depth >= MAX_NESTING {
                    return Err(self.err(format!("forms nest more than {MAX_NESTING} deep"), line, col));
                }
                self.i += 1;
                self.col += 1;
                self.depth += 1;
                let mut items = Vec::new();
                loop {
                    match self.skip_ws() {
                        None => {
                            return Err(self.err(format!("unclosed '(' opened at {line}:{col}"), line, col));
                        }
                        Some(b')') => {
                            self.i += 1;
                            self.col += 1;
                            self.depth -= 1;
                            return Ok(Sexp::new(SK::List(items.into()), line, col));
                        }
                        Some(b) => items.push(self.expr(b)?),
                    }
                }
            }
            b')' => Err(self.err("unexpected ')'", line, col)),
            b'"' => {
                self.i += 1;
                self.col += 1;
                let start = self.i;
                let bytes = self.src.as_bytes();
                let mut scan = self.i;
                while scan < bytes.len() {
                    let b = bytes[scan];
                    if matches!(b, b'"' | b'\\') {
                        break;
                    }
                    if b == b'\n' {
                        self.line += 1;
                        self.col = 1;
                        scan += 1;
                    } else if b < 0x80 {
                        self.col += 1;
                        scan += 1;
                    } else {
                        let ch = self.src[scan..].chars().next().unwrap();
                        self.col += 1;
                        scan += ch.len_utf8();
                    }
                }
                if bytes.get(scan) == Some(&b'"') {
                    let s = self.src[start..scan].to_string();
                    self.i = scan + 1;
                    self.col += 1;
                    return Ok(Sexp::new(SK::Str(s), line, col));
                }
                // Fallback when string has escape sequences or is unterminated.
                let mut s = String::from(&self.src[start..scan]);
                self.i = scan;
                loop {
                    match self.bump() {
                        None => return Err(self.err("unterminated string", line, col)),
                        Some('"') => break,
                        Some('\\') => match self.bump() {
                            Some('n') => s.push('\n'),
                            Some('t') => s.push('\t'),
                            Some(c @ ('"' | '\\')) => s.push(c),
                            Some(c) => return Err(self.err(format!("unknown escape '\\{c}' in a string: the escapes are \\n \\t \\\" \\\\ (a path can use /)"), line, col)),
                            None => return Err(self.err("unterminated string", line, col)),
                        },
                        Some(c) => s.push(c),
                    }
                }
                Ok(Sexp::new(SK::Str(s), line, col))
            }
            _ => {
                let start = self.i;
                let bytes = self.src.as_bytes();
                while self.i < bytes.len() {
                    let b = bytes[self.i];
                    if b < 0x80 {
                        if matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c | b'(' | b')' | b'"' | b';') {
                            break;
                        }
                        self.i += 1;
                        self.col += 1;
                    } else {
                        let ch = self.src[self.i..].chars().next().unwrap();
                        if ch.is_whitespace() {
                            break;
                        }
                        self.i += ch.len_utf8();
                        self.col += 1;
                    }
                }
                let s = &self.src[start..self.i];
                let k = if looks_numeric(s) {
                    let (v, u) = number(s).map_err(|m| self.err(m, line, col))?;
                    let digits = &s[..s.len() - u.map_or(0, |u| u.name.len())];
                    let exact = match number_written(s).map(|w| w.1) {
                        Some(r) => ink_core::exact::Exact::of(r),
                        None => ink_core::exact::Exact { ratio: None, band: ink_core::interval::I::new(v.next_down().next_down().next_down(), v.next_up().next_up().next_up()) },
                    };
                    // Preserve digits the displayed float would lose, including limits longer than Ratio carries.
                    let written = u.map(|u| Written::Here(u, digits.parse().unwrap_or(v)));
                    let decimal = if exact.ratio.is_none() { decimal(s, u) } else { None };
                    let lost = decimal.is_some() || (digits.len() > f64::DIGITS as usize && digits.parse::<f64>().is_ok_and(|x| Ratio::shown(x) != Ratio::of_decimal(digits)));
                    SK::Num(v, written, Some(Literal { exact, digits: lost.then(|| Arc::from(digits)), decimal }))
                } else {
                    SK::Sym(s.to_string())
                };
                Ok(Sexp::new(k, line, col))
            }
        }
    }
}

pub(crate) fn decimal(s: &str, unit: Option<&Unit>) -> Option<Arc<Fraction>> {
    let one = Ratio { n: 1, d: 1 };
    let scale = unit.map_or(Some(one), |u| units::exact(one, u))?;
    let digits = &s[..s.len() - unit.map_or(0, |u| u.name.len())];
    Fraction::decimal(digits, scale).map(Arc::new)
}

pub fn number(s: &str) -> Result<(f64, Option<&'static Unit>), String> {
    number_as(s, None)
}

/// `s`'s value and unit, its error saying how to write `q` (or any number), not every unit.
fn number_as(s: &str, q: Option<Quantity>) -> Result<(f64, Option<&'static Unit>), String> {
    let b = s.as_bytes();
    let mut i = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
        i += 1;
    }
    if i < b.len() && matches!(b[i], b'e' | b'E') {
        let j = i + 1 + usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
        if b.get(j).is_some_and(u8::is_ascii_digit) {
            i = j;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
        }
    }
    let (digits, rest) = s.split_at(i);
    let malformed = || format!("malformed number '{s}'");
    let u = match rest {
        "" => None,
        r if r.starts_with(['e', 'E', '.', '+', '-']) || r.starts_with(|c: char| c.is_ascii_digit()) => return Err(malformed()),
        r => Some(units::unit(r).ok_or_else(|| {
            let like = match q {
                Some(q) => format!("{} like {}", q.name(), units::examples(q)),
                None => "a number like 10, 10mm, 45deg or 2.5in".to_string(),
            };
            let all = "(`ink spec --section units` lists every unit)";
            if r.contains(['[', ']', '{', '}', ',']) {
                return format!("'{s}' is not a number: ink has no [ ] {{ }} or commas, a list is (vec 1 2 3)");
            }
            if digits.is_empty() {
                return format!("'{s}' is not a number: write {like}");
            }
            // 1/mm means a reciprocal, not N/mm.
            if let Some(u) = r.strip_prefix('/').filter(|u| units::unit(u).is_some()) {
                return format!("unknown unit '{r}' in '{s}': a reciprocal is (/ {digits} 1{u})");
            }
            // A multiple the language has no unit for is what it says: the unit nearest in spelling is another size.
            if let Some((ten, u)) = units::prefixed(r) {
                let (m, e) = digits.split_once(['e', 'E']).unwrap_or((digits, "0"));
                return match e.parse::<i32>() {
                    Ok(e) => format!("unknown unit '{r}' in '{s}': write {m}e{}{}", e.saturating_add(ten), u.name),
                    Err(_) => malformed(),
                };
            }
            // A unit spelled without its '*' or in another case ('Nm', 'Kg'), then the common units: 'degs' is 'deg', not 'degC'.
            let names = || units::names().filter(|u| !units::shrinks(r, u));
            let respelt = names().find(|u| u.replace('*', "") == r).or_else(|| {
                // Of two that differ by case, the one that starts as written: 'MOhm' is 'Mohm', never 'mohm'.
                names().filter(|u| u.replace('*', "").eq_ignore_ascii_case(&r.replace('*', ""))).min_by_key(|u| !r.starts_with(&u[..1]))
            });
            let near = respelt.map(|u| format!("did you mean '{u}'?"));
            match near.or_else(|| crate::words::closest(r, ["mm", "deg", "in", "N", "s", "g", "kg", "MPa"].into_iter())).or_else(|| crate::words::closest(r, names())) {
                Some(m) => format!("unknown unit '{r}' in '{s}': {m}"),
                None => format!("unknown unit '{r}' in '{s}': write {like} {all}"),
            }
        })?),
    };
    let v = match u {
        Some(u) => units::read(digits, u),
        None => digits.parse::<f64>().ok(),
    }
    .ok_or_else(malformed)?;
    // A literal past the f64 range is not silently infinite, or zero.
    let mantissa = digits.split(['e', 'E']).next().unwrap_or("");
    if !v.is_finite() || (v == 0.0 && mantissa.bytes().any(|c| matches!(c, b'1'..=b'9')) && !matches!(u.map(|u| u.scale), Some(units::Scale::Offset { .. }))) {
        return Err(format!("number '{s}' is outside the range of a double"));
    }
    Ok((v, u))
}

/// `s`'s float and what it writes, its digits times its unit, where a fraction carries that.
pub(crate) fn number_written(s: &str) -> Option<(f64, ink_core::exact::Ratio)> {
    let (v, u) = number(s).ok()?;
    let r = ink_core::exact::Ratio::of_decimal(&s[..s.len() - u.map_or(0, |u| u.name.len())])?;
    Some((v, u.map_or(Some(r), |u| units::exact(r, u))?))
}

pub fn number_of(s: &str, q: Quantity, what: &str) -> Result<f64, String> {
    let (v, u) = number_as(s, Some(q))?;
    match u {
        Some(u) if u.quantity != q => Err(units::wrong(u, q, what)),
        _ => Ok(v),
    }
}

fn looks_numeric(s: &str) -> bool {
    let b = s.as_bytes();
    match b[0] {
        b'0'..=b'9' => true,
        b'-' | b'+' | b'.' => b.len() > 1 && (b[1].is_ascii_digit() || (b[1] == b'.' && b.len() > 2 && b[2].is_ascii_digit())),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_nested_forms_and_reports_unclosed() {
        let v = parse("(def a (+ 1 -2.5e1)) ; comment\n(sym \"s\\\"q\")").unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].to_string(), "(def a (+ 1 -25))");
        assert_eq!(v[1].list().unwrap()[1].to_string(), "\"s\\\"q\"");
        assert_eq!(v[1].line, 2);
        assert!(parse("(a (b c)").unwrap_err().msg.contains("unclosed"));
    }

    #[test]
    fn deep_nesting_is_an_error() {
        let deep = |n: usize| format!("{}{}", "(".repeat(n), ")".repeat(n));
        assert!(parse(&deep(MAX_NESTING)).is_ok());
        let e = parse(&deep(1_000_000)).unwrap_err();
        assert!(e.msg.contains("nest more than 512 deep"), "{}", e.msg);
    }

    #[test]
    fn reads_units_as_the_languages() {
        let v = |s: &str| number(s).unwrap().0;
        assert_eq!(v("2.7g/cm3").to_bits(), 0.0027f64.to_bits());
        assert_eq!(v("1270kg/m3").to_bits(), 0.00127f64.to_bits());
        assert_eq!(v("7.85e3kg/m3").to_bits(), 0.00785f64.to_bits());
        assert_eq!(v("2.5e-3m").to_bits(), 2.5f64.to_bits());
        assert!((v("0.284lb/in3") - 0.007861).abs() < 1e-6);
        assert_eq!(v("-0.25in"), -6.35);
        assert_eq!(number("5N*m").unwrap().1.unwrap().quantity, Quantity::Torque);
        assert!(number("5").unwrap().1.is_none());
        assert_eq!(v("1e3"), 1000.0);
        assert!(number("1x2").unwrap_err().contains("unknown unit 'x2'"));
        assert_eq!(number("5degs").unwrap_err(), "unknown unit 'degs' in '5degs': did you mean 'deg'?");
        assert_eq!(number("3mn").unwrap_err(), "unknown unit 'mn' in '3mn': did you mean 'mm'?", "a typo keeps its first letter");
        for (s, u) in [("5Nm", "N*m"), ("5Nmm", "N*mm"), ("5Kg", "kg"), ("5mpa", "MPa"), ("5n*m", "N*m")] {
            assert_eq!(number(s).unwrap_err(), format!("unknown unit '{}' in '{s}': did you mean '{u}'?", &s[1..]), "a unit without its * or in another case");
        }
        for (s, q) in [("1C", Quantity::Charge), ("1degC", Quantity::Temperature), ("1F", Quantity::Capacitance), ("1degF", Quantity::Temperature), ("1H", Quantity::Inductance)] {
            assert_eq!(number(s).unwrap().1.unwrap().quantity, q, "{s}");
        }
        assert_eq!([v("1h"), v("1e3A"), v("1e-3V")], [3600.0, 1000.0, 0.001]);
        for (s, u) in [("5v", "V"), ("5Ohm", "ohm"), ("5mOhm", "mohm"), ("5kOhm", "kohm"), ("5MOhm", "Mohm"), ("5KV", "kV"), ("5mah", "mAh")] {
            assert_eq!(number(s).unwrap_err(), format!("unknown unit '{}' in '{s}': did you mean '{u}'?", &s[1..]));
        }
        // A multiple there is no unit for is said by its size, never as the unit nearest in spelling, a billionth of it.
        for (s, says) in [
            ("1MA", "1e6A"),
            ("1MV", "1e6V"),
            ("1MH", "1e6H"),
            ("1MF", "1e6F"),
            ("1MAh", "1e6Ah"),
            ("1MWh", "1e6Wh"),
            ("2.5e3MW", "2.5e9W"),
            ("5mPa", "5e-3Pa"),
            ("5MHz", "5e6Hz"),
            ("5us", "5e-6s"),
            ("1PF", "1e15F"),
            ("3km2", "3e6m2"),
            ("5µm", "5e-6m"),
        ] {
            let unit = s.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | 'e'));
            assert_eq!(number(s).unwrap_err(), format!("unknown unit '{unit}' in '{s}': write {says}"));
            assert!(number(says).is_ok(), "{says}");
        }
        for s in ["1MAH", "1MWH", "1Mah", "5MM"] {
            assert!(!number(s).unwrap_err().contains("did you mean"), "{}", number(s).unwrap_err());
        }
        assert_eq!(number("inf").unwrap_err(), "'inf' is not a number: write a number like 10, 10mm, 45deg or 2.5in");
        assert_eq!(number("2/mm").unwrap_err(), "unknown unit '/mm' in '2/mm': a reciprocal is (/ 2 1mm)");
        assert!(number("3furlong").unwrap_err().ends_with("write a number like 10, 10mm, 45deg or 2.5in (`ink spec --section units` lists every unit)"));
        assert_eq!(number_of("abc", Quantity::Time, "--t").unwrap_err(), "'abc' is not a number: write a time like 5s, 5ms or 5min");
        assert_eq!(number("3]").unwrap_err(), "'3]' is not a number: ink has no [ ] { } or commas, a list is (vec 1 2 3)");
        assert!(number("1x2").unwrap_err().len() < 120, "one line, not the unit table");
        assert!(number("1e").unwrap_err().contains("malformed"));
        assert!(number("1.2.3").unwrap_err().contains("malformed"));
        assert!(number("1e999in").unwrap_err().contains("outside the range"));
        assert!((v("-459.67degF") + 273.15).abs() < 1e-9);
        assert!(number_of("50lbf", Quantity::Pressure, "pressure").unwrap_err().contains("lbf is a force"));
        let e = &parse("(force 0 0 -50lbf)").unwrap()[0];
        assert_eq!(e.to_string(), "(force 0 0 -50lbf)");
        assert!((e.list().unwrap()[3].num().unwrap() + 222.411).abs() < 1e-3);
        assert_eq!(number_of("2", Quantity::Pressure, "pressure").unwrap(), 2.0);
    }
}
