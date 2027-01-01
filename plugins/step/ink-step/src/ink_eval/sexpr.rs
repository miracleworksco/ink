//! The S-expression reader: Ink source text to `SExpr` trees.

#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub name: String,
    pub value: SExpr,
    pub text: Option<String>,
    pub hidden: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SExpr {
    Num(f64, bool), // (value, is_angle_deg)
    Str(String),
    Sym(String),
    List(Vec<SExpr>),
    /// Head of a nested structural loop. Its body is substituted once the item is known.
    For(Vec<Binding>),
}

impl SExpr {
    /// Bit-exact structural ordering (including `NaN`/`-NaN` and `-0.0`/`+0.0` via `f64::to_bits`),
    /// shared by opening deduplication and source-form matching.
    pub fn structural_cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        let tag = |e: &Self| match e {
            Self::Num(..) => 0u8,
            Self::Str(_) => 1,
            Self::Sym(_) => 2,
            Self::List(_) => 3,
            Self::For(_) => 4,
        };
        match (self, other) {
            (Self::Num(a, da), Self::Num(b, db)) => a.to_bits().cmp(&b.to_bits()).then_with(|| da.cmp(db)),
            (Self::Str(a), Self::Str(b)) => a.cmp(b),
            (Self::Sym(a), Self::Sym(b)) => a.cmp(b),
            (Self::For(a), Self::For(b)) => {
                for (x, y) in a.iter().zip(b) {
                    let order = x.name.cmp(&y.name).then_with(|| x.value.structural_cmp(&y.value)).then_with(|| x.text.cmp(&y.text)).then_with(|| x.hidden.cmp(&y.hidden));
                    if order != Ordering::Equal {
                        return order;
                    }
                }
                a.len().cmp(&b.len())
            }
            (Self::List(a), Self::List(b)) => {
                for (x, y) in a.iter().zip(b.iter()) {
                    let o = x.structural_cmp(y);
                    if o != Ordering::Equal {
                        return o;
                    }
                }
                a.len().cmp(&b.len())
            }
            _ => tag(self).cmp(&tag(other)),
        }
    }

    pub fn structural_eq(&self, other: &Self) -> bool {
        self.structural_cmp(other).is_eq()
    }
}

pub fn parse_sexp(src: &str) -> Result<Vec<SExpr>, String> {
    let tokens = tokenize(src)?;
    let mut pos = 0;
    let mut forms = Vec::new();
    while pos < tokens.len() {
        forms.push(parse_one(&tokens, &mut pos)?);
    }
    Ok(forms)
}

#[derive(Clone, Debug)]
enum Tok {
    LParen,
    RParen,
    Str(String),
    Atom(String),
}

fn tokenize(src: &str) -> Result<Vec<Tok>, String> {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    let mut out = Vec::new();
    while i < n {
        let c = bytes[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c == b';' {
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
        } else if c == b'(' {
            out.push(Tok::LParen);
            i += 1;
        } else if c == b')' {
            out.push(Tok::RParen);
            i += 1;
        } else if c == b'"' {
            i += 1;
            // Read as characters, as the kernel reads them: a spec's `↧` or `Ø` is one, not the
            // Latin-1 reading of its bytes.
            let mut s = String::new();
            let mut chars = src[i..].chars();
            let mut closed = false;
            while let Some(c) = chars.next() {
                match c {
                    '"' => {
                        closed = true;
                        break;
                    }
                    '\\' => match chars.next() {
                        Some('n') => s.push('\n'),
                        Some('t') => s.push('\t'),
                        Some('r') => s.push('\r'),
                        Some(other) => s.push(other),
                        None => break,
                    },
                    c => s.push(c),
                }
            }
            if !closed {
                return Err("unterminated string literal".into());
            }
            i = n - chars.as_str().len();
            out.push(Tok::Str(s));
        } else {
            let start = i;
            while i < n && !bytes[i].is_ascii_whitespace() && bytes[i] != b'(' && bytes[i] != b')' && bytes[i] != b';' && bytes[i] != b'"' {
                i += 1;
            }
            out.push(Tok::Atom(src[start..i].to_string()));
        }
    }
    Ok(out)
}

fn parse_one(toks: &[Tok], pos: &mut usize) -> Result<SExpr, String> {
    match toks.get(*pos) {
        None => Err("unexpected EOF".into()),
        Some(Tok::LParen) => {
            *pos += 1;
            let mut items = Vec::new();
            while let Some(t) = toks.get(*pos) {
                if matches!(t, Tok::RParen) {
                    *pos += 1;
                    return Ok(SExpr::List(items));
                }
                items.push(parse_one(toks, pos)?);
            }
            Err("unclosed '('".into())
        }
        Some(Tok::RParen) => Err("unexpected ')'".into()),
        Some(Tok::Str(s)) => {
            *pos += 1;
            Ok(SExpr::Str(s.clone()))
        }
        Some(Tok::Atom(a)) => {
            *pos += 1;
            if let Some(num) = number(a)? {
                return Ok(num);
            }
            // The kernel's constant `inf` (`ink-lang/src/words.rs`), read as a number where it is
            // written: shapes read their bounds off the tree before any evaluation.
            if a == "inf" {
                return Ok(SExpr::Num(f64::INFINITY, false));
            }
            Ok(SExpr::Sym(a.clone()))
        }
    }
}

/// One of the kernel's units: a literal `x<unit>` reads `(x - zero) * scale` in its quantity's base
/// unit, an angle (or an angle's rate) carrying degrees.
#[derive(serde::Deserialize)]
struct Unit {
    scale: f64,
    zero: f64,
    angle: bool,
}

/// The kernel's units (`ink-lang/src/units.rs`), checked against the kernel by `tests/test_units.py`.
fn units() -> &'static std::collections::HashMap<String, Unit> {
    static UNITS: std::sync::OnceLock<std::collections::HashMap<String, Unit>> = std::sync::OnceLock::new();
    UNITS.get_or_init(|| serde_json::from_str(include_str!("units.json")).expect("units.json is the kernel's unit table"))
}

/// `a` read as the kernel reads a literal (`ink-lang/src/sexp.rs` `number_as`): sign, digits and
/// points, an exponent, then a unit of the kernel's. `None` when `a` is a name, not a number.
pub(crate) fn number(a: &str) -> Result<Option<SExpr>, String> {
    let b = a.as_bytes();
    let mut i = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    if !(b.get(i).is_some_and(u8::is_ascii_digit) || (b.get(i) == Some(&b'.') && b.get(i + 1).is_some_and(u8::is_ascii_digit))) {
        return Ok(None);
    }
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
    let (digits, rest) = a.split_at(i);
    let v: f64 = digits.parse().map_err(|_| format!("malformed number '{a}'"))?;
    if rest.is_empty() {
        return Ok(Some(SExpr::Num(v, false)));
    }
    let u = units().get(rest).ok_or_else(|| format!("unknown unit '{rest}' in '{a}'"))?;
    Ok(Some(SExpr::Num((v - u.zero) * u.scale, u.angle)))
}

#[cfg(test)]
mod unit_tests {
    use super::{SExpr, number};

    #[test]
    fn literals_read_as_the_kernel_reads_them() {
        let read = |a: &str| match number(a) {
            Ok(Some(SExpr::Num(v, angle))) => (v, angle),
            other => panic!("{a}: {other:?}"),
        };
        let close = |a: &str, want: f64, angle: bool| {
            let (v, got) = read(a);
            assert!((v - want).abs() <= 1e-9 * want.abs().max(1.0), "{a}: {v} != {want}");
            assert_eq!(got, angle, "{a}: angle");
        };
        close("60rpm", 360.0, true);
        close("90deg/s", 90.0, true);
        close("1rad", 180.0 / std::f64::consts::PI, true);
        close("30deg", 30.0, true);
        close("2mm", 2.0, false);
        close("1in", 25.4, false);
        close("3cm", 30.0, false);
        close("2m", 2000.0, false);
        close("5ms", 0.005, false);
        close("1kg", 1000.0, false);
        close("2.7g/cm3", 2.7e-3, false);
        close("1e2mm", 100.0, false);
        close("-.5mm", -0.5, false);
        close("212degF", 100.0, false);
        close("7", 7.0, false);
        // Every unit of the kernel's reads.
        let table: serde_json::Map<String, serde_json::Value> = serde_json::from_str(include_str!("units.json")).unwrap();
        assert!(table.len() > 50);
        for name in table.keys() {
            read(&format!("1{name}"));
        }
    }

    #[test]
    fn names_stay_names_and_unknown_units_are_refused() {
        for a in ["width", "-", "+", "x2", ".", "nan", "infinity"] {
            assert_eq!(number(a), Ok(None), "{a}");
        }
        for a in ["3furlong", "2mmm", "1.5Mpa", "1.2.3mm"] {
            assert!(number(a).is_err(), "{a}");
        }
        assert_eq!(super::parse_sexp("inf").unwrap(), vec![SExpr::Num(f64::INFINITY, false)]);
    }
}
