//! Fits and tolerances the caller puts on dimensions (`--fit d28=H7`): each lettered after every figure that reads its size.

use crate::features::same_size;
use crate::text::{capitals, number};
use std::sync::{Arc, OnceLock};

/// A size as the sheet letters it, and what is lettered after it.
#[derive(Clone, Debug, PartialEq)]
pub struct Fit {
    pub diameter: bool,
    pub size: f64,
    pub text: String,
}

impl std::str::FromStr for Fit {
    type Err = String;

    fn from_str(s: &str) -> Result<Fit, String> {
        let bad = || format!("'{s}' is not SIZE=TEXT, as d28=H7 for a diameter or 54=\u{b1}0.05 for a length");
        let (size, text) = s.split_once('=').ok_or_else(bad)?;
        let bare = size.trim().trim_start_matches(['d', 'D', '\u{d8}', '\u{f8}', '\u{2300}']);
        let value = bare.trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0).ok_or_else(bad)?;
        if text.trim().is_empty() {
            return Err(bad());
        }
        Ok(Fit { diameter: bare.len() < size.trim().len(), size: value, text: capitals(text.trim()).replace("+/-", "\u{b1}").replace("+-", "\u{b1}") })
    }
}

/// Sizes whose ordinary lettering or grouping could hide a fit need the
/// original measurement. Keep one shared set of selectors for the sheet.
#[derive(Clone, Debug, Default)]
pub struct Precision {
    pub(crate) fits: Arc<[Fit]>,
    pub(crate) tol: f64,
    roundoff: f64,
    places: usize,
    // A rounded neighbour isn't a valid suggestion for a missing fit.
    approximate: Arc<[OnceLock<()>]>,
    // Grouping and lettering can both encounter an ambiguous value. Refuse
    // the sheet before exporting it, even if another feature matched.
    pub(crate) unresolved: Arc<OnceLock<String>>,
}

impl Precision {
    pub(crate) fn new(fits: &[Fit], extent: f64) -> Result<Self, String> {
        let tol = 2.0 * crate::trace::crossing_precision(extent);
        // Both a selector and any alternative suggested on refusal must
        // be resolvable at this scale. Two adjacent half-units cannot overlap.
        let places = (2..=Self::FIT_PLACES).rev().find(|&p| tol < 0.5 * 10f64.powi(-(p as i32))).unwrap_or(0);
        for fit in fits {
            if places == 0 || number(fit.size, places).parse::<f64>() != Ok(fit.size) {
                return Err(format!("--fit {}: the model is too large to resolve that nominal at tracing precision", fit.selector()));
            }
        }
        let approximate = fits.iter().map(|_| OnceLock::new()).collect();
        Ok(Self { fits: fits.into(), tol, places, roundoff: 2.0 * f64::EPSILON * extent, approximate, ..Self::default() })
    }

    const FIT_PLACES: usize = 6;

    pub(crate) fn uncertain_face(&self, size: f64) {
        let _ = self.unresolved.set(format!("--fit: the traced edges near {} mm do not establish a unique straight face", number(size, 2)));
    }

    pub(crate) fn near(&self, diameter: bool, v: f64) -> bool {
        self.fits.iter().any(|f| f.diameter == diameter && (f.size - v).abs() <= 0.01 && same_size(f.size, v))
    }

    /// Recover the shortest decimal consistent with the two traced ends.
    /// A nearby size that cannot be represented must never round onto a fit.
    /// A bore's diameter and depth identify it together. Preserve the companion
    /// figure too, so two different instructions cannot share one table row.
    pub(crate) fn figure(&self, diameter: bool, v: f64, companion: bool) -> String {
        let near = self.near(diameter, v);
        if !near && !companion {
            return number(v, 2);
        }
        // A fitted bore doesn't ask for extra precision on its depth.
        // Preserve plain decimals from polished crossings only where they
        // round-trip through the subtraction of two coordinates.
        let tolerance = if !near && !diameter { self.roundoff } else { self.tol };
        let finest = number(v, Self::FIT_PLACES).parse::<f64>().unwrap();
        for fit in self.fits.iter().filter(|f| f.diameter == diameter) {
            // Refuse both a distinct measurement that would round onto this fit
            // and a trace too coarse to separate it from the next nominal.
            if (fit.size == finest) != ((fit.size - v).abs() <= self.tol) {
                let _ = self.unresolved.set(format!("--fit {}: cannot distinguish this nominal from the measured size at drawing precision", fit.selector()));
            }
        }
        let mut distinct = None;
        for places in 2..=self.places {
            let label = number(v, places);
            let nominal = label.parse::<f64>().unwrap();
            if (nominal - v).abs() <= tolerance {
                return label;
            }
            // A non-decimal neighbour only needs enough digits to stay distinct.
            if distinct.is_none() && !self.fits.iter().any(|f| f.matches(diameter, nominal)) {
                distinct = Some(label);
            }
        }
        for (fit, flag) in self.fits.iter().zip(self.approximate.iter()) {
            if fit.diameter == diameter && same_size(fit.size, v) {
                let _ = flag.set(());
            }
        }
        distinct.unwrap_or_else(|| {
            let _ = self.unresolved.set("--fit: a nearby size cannot be distinguished at drawing precision".into());
            number(v, 2)
        })
    }

    pub(crate) fn size(&self, v: f64) -> String {
        self.figure(false, v, false)
    }

    pub(crate) fn diameter(&self, v: f64) -> String {
        self.figure(true, v, false)
    }

    pub(crate) fn alike(&self, diameter: bool, a: f64, b: f64, companion: bool) -> bool {
        if self.near(diameter, a) || self.near(diameter, b) || companion {
            // Never average a matching and a nonmatching size into a third nominal.
            (a - b).abs() <= 2.0 * self.tol && self.figure(diameter, a, companion) == self.figure(diameter, b, companion)
        } else {
            same_size(a, b)
        }
    }

    pub(crate) fn same_diameter(&self, a: f64, b: f64) -> bool {
        self.alike(true, a, b, false)
    }

    pub(crate) fn same(&self, a: f64, b: f64) -> bool {
        self.alike(false, a, b, false)
    }

    pub(crate) fn same_opt(&self, a: Option<f64>, b: Option<f64>) -> bool {
        match (a, b) {
            (Some(x), Some(y)) => self.same(x, y),
            _ => a.is_none() && b.is_none(),
        }
    }
}

impl Fit {
    fn matches(&self, diameter: bool, size: f64) -> bool {
        self.diameter == diameter && self.size == size
    }

    fn selector(&self) -> String {
        format!("{}{}", if self.diameter { "d" } else { "" }, self.size)
    }
}

pub(super) fn check(fits: &[Fit]) -> Result<(), String> {
    for (i, fit) in fits.iter().enumerate() {
        if !fit.size.is_finite() || fit.size <= 0.0 || number(fit.size, Precision::FIT_PLACES).parse::<f64>() != Ok(fit.size) {
            return Err(format!("--fit {}: use a positive nominal with at most {} decimal places in mm", fit.selector(), Precision::FIT_PLACES));
        }
        if let Some(other) = fits[..i].iter().find(|f| f.matches(fit.diameter, fit.size) && f.text != fit.text) {
            return Err(format!("--fit {}: conflicting assignments '{}' and '{}'. Give one fit per nominal.", fit.selector(), other.text, fit.text));
        }
    }
    Ok(())
}

/// `line` with each fit after the figures it is for. A count, an angle, a radius, a thread's numbers, a bolt circle and
/// a size given as a bound are no such figures.
pub fn fitted(fits: &[Fit], line: &str) -> String {
    if fits.is_empty() {
        return line.into();
    }
    let mut out = String::new();
    let mut from = 0;
    for (diameter, v, _, end) in figures(line) {
        out.push_str(&line[from..end]);
        from = end;
        if let Some(fit) = fits.iter().find(|f| f.matches(diameter, v)) {
            out.push(' ');
            out.push_str(&fit.text);
        }
    }
    out + &line[from..]
}

/// The sizes `line` states: whether a diameter, the figure, and where it starts and ends.
fn figures(line: &str) -> Vec<(bool, f64, usize, usize)> {
    let mut found = Vec::new();
    if line.ends_with(" BC") || line.ends_with(" MAX") || line.ends_with(" PITCH") || line.ends_with(" OMITTED AS SHOWN") {
        return found;
    }
    // A pitch or a whole inch in a thread designation is not a length.
    let bare = line.split_once("× ").filter(|(count, _)| count.chars().all(|c| c.is_ascii_digit())).map_or(line, |(_, rest)| rest);
    let designation = super::threads::thread_size(bare).is_some();
    let mut from = 0;
    while let Some(at) = line[from..].find(|c: char| c.is_ascii_digit()).map(|n| from + n) {
        let end = line[at..].find(|c: char| !(c.is_ascii_digit() || c == '.')).map_or(line.len(), |n| at + n);
        let before = line[..at].chars().next_back();
        let diameter = before == Some('\u{d8}');
        if (diameter || before == Some('↧') || !designation && matches!(before, None | Some(' ')))
            && line[end..].chars().next().is_none_or(|c| c == ' ')
            && !line[end..].starts_with(" WALLS")
        {
            found.extend(line[at..end].parse().ok().map(|v| (diameter, v, at, end)));
        }
        from = end;
    }
    found
}

/// Refused where a fit stands after no figure of the sheet's `lines`: a tolerance left off a sheet is a part made wrong.
pub(super) fn all_lettered(precision: &Precision, lines: impl Iterator<Item = impl AsRef<str>>) -> Result<(), String> {
    let fits = &precision.fits;
    let mut read = std::collections::BTreeSet::new();
    let mut marked = std::collections::BTreeSet::new();
    for line in lines {
        let line = line.as_ref();
        let mut after = 0;
        for (diameter, value, start, end) in figures(line) {
            if start < after {
                continue; // A number in the previous fit's text is not another dimension.
            }
            read.insert(format!("{}{value}", if diameter { "d" } else { "" }));
            if let Some(fit) = fits.iter().find(|f| f.matches(diameter, value))
                && let Some(rest) = line[end..].strip_prefix(' ').and_then(|s| s.strip_prefix(&fit.text))
                && (rest.is_empty() || rest.starts_with(' '))
            {
                marked.insert(fit.selector());
                after = line.len() - rest.len();
            }
        }
    }
    let Some((i, fit)) = fits.iter().enumerate().find(|(_, f)| !marked.contains(&f.selector())) else {
        return Ok(());
    };
    if precision.approximate[i].get().is_some() {
        return Err(format!(
            "--fit {}={}: no exact match. The nearby measured size cannot be represented within {} decimal places in mm. Its rounded label cannot take a fit.",
            fit.selector(),
            fit.text,
            precision.places
        ));
    }
    let read = if read.is_empty() { "no size".to_string() } else { read.into_iter().collect::<Vec<_>>().join(", ") };
    Err(format!("--fit {}={}: no matching size on this sheet. Figures include {read} (d is a diameter, coordinates are excluded)", fit.selector(), fit.text))
}

#[test]
fn a_fit_goes_after_the_figure_it_is_for_and_nowhere_else() {
    let fits = ["d28=H7", "8=+0.05/0", "d12=h6", "4=0.1"].map(|s| s.parse::<Fit>().unwrap());
    let lines = [
        ("\u{2334} \u{d8}28 \u{21a7}8", "\u{2334} \u{d8}28 H7 \u{21a7}8 +0.05/0"),
        ("4\u{d7} \u{d8}12 THRU", "4\u{d7} \u{d8}12 h6 THRU"),
        ("M8\u{d7}1.25 - 6H", "M8\u{d7}1.25 - 6H"),
        ("EQ SP ON \u{d8}28 BC", "EQ SP ON \u{d8}28 BC"),
        ("M24 × 4 ↧8", "M24 × 4 ↧8 +0.05/0"),
        ("Ø12 THRU 4 WALLS", "Ø12 h6 THRU 4 WALLS"),
        ("R8", "R8"),
        ("28", "28"),
        ("8 MAX", "8 MAX"),
    ];
    for (line, want) in lines {
        assert_eq!(fitted(&fits, line), want);
    }
    let lettered = lines.map(|l| l.1);
    assert_eq!(all_lettered(&Precision::new(&fits[..3], 80.0).unwrap(), lettered.into_iter()), Ok(()));
    let left = all_lettered(&Precision::new(&fits, 80.0).unwrap(), lettered.into_iter()).unwrap_err();
    assert!(left.contains("4=0.1") && left.contains("d28"), "{left}");
    for bad in ["28", "x=H7", "d28=", "d-3=H7"] {
        assert!(bad.parse::<Fit>().is_err(), "{bad}");
    }
}

#[test]
fn fits_are_unique_per_kind_and_exact_nominal() {
    let fits = ["d6.354=H7", "6.354=±0.001", "Ø6.3540=H7", "d6.354=P7"].map(|s| s.parse::<Fit>().unwrap());
    assert!(check(&fits).unwrap_err().contains("conflicting"));
    assert!(check(&fits[..3]).is_ok());
    assert_eq!(fitted(&fits[..3], "Ø6.354 ↧6.354"), "Ø6.354 H7 ↧6.354 ±0.001");
    assert_eq!(fitted(&fits[..3], "Ø6.35401 ↧6.35"), "Ø6.35401 ↧6.35");
    assert!(check(&["d6.3540001=H7".parse().unwrap()]).is_err());
    assert!(all_lettered(&Precision::new(&fits[..1], 80.0).unwrap(), ["Ø6.354 ↧8 H7", "Ø6.354 H70"].into_iter()).is_err());
}

#[test]
fn fits_follow_trace_resolution_and_only_their_own_kind() {
    // Identical 13/64 inch holes straddle a five-place rounding boundary.
    let (a, b) = (5.15937499, 5.15937501);
    for (s, label) in [("80=±0.1", "5.16"), ("5.159375=±0.01", "5.16"), ("d5.159375=H7", "5.159375")] {
        let p = Precision::new(&[s.parse().unwrap()], 80.0).unwrap();
        assert!(p.same_diameter(a, b));
        assert_eq!(p.diameter(a), label);
        assert_eq!(p.diameter(b), label);
        assert_eq!(p.size(59.8503216), "59.85");
        assert!(p.unresolved.get().is_none());
    }
    let fine = ["d5.159375=H7", "d5.159376=P7"].map(|s| s.parse().unwrap());
    assert!(Precision::new(&fine, 600.0).is_err());
    let p = Precision::new(&["d6.354=H7".parse().unwrap()], 600.0).unwrap();
    p.diameter(6.354001);
    assert!(p.unresolved.get().is_some());
}

#[test]
fn a_rounded_dimension_is_neither_a_nominal_nor_a_suggested_fit() {
    for ext in [80.0, 300.0] {
        let p = Precision::new(&["d3.33=H7".parse().unwrap()], ext).unwrap();
        let label = format!("Ø{}", p.diameter(10.0 / 3.0));
        let err = all_lettered(&p, [label].into_iter()).unwrap_err();
        assert!(err.contains("cannot be represented") && !err.contains("d3.333"), "{err}");
        let p = Precision::new(&["d6=H7".parse().unwrap()], ext).unwrap();
        assert_eq!(p.figure(false, 25.0 / 3.0, true), "8.33");
        assert_eq!(p.figure(false, 20.0 - 11.996, true), "8.004");
    }
}
