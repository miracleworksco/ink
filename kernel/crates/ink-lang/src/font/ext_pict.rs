//! Extended_Pictographic (UAX #44 / UTS #51), so lettering reads the
//! grapheme a ZWJ extends to just as HarfRust's shaper does.

mod table;

// Whether c is Extended_Pictographic: a ZWJ extends the grapheme before
// it to a character that is (UAX #29 GB11).
#[rustfmt::skip]
pub(super) fn is(c: char) -> bool {
    use std::cmp::Ordering::*;
    let u = c as u32;
    table::RUNS.binary_search_by(|&(lo, hi)| if u < lo { Greater } else if u > hi { Less } else { Equal }).is_ok()
}

#[cfg(test)]
mod tests {
    use super::is;

    // U+2605 BLACK STAR is Extended_Pictographic in Unicode 16 but not in
    // Unicode 18 (what pinned harfrust 0.15.0 uses): a stale local table
    // let a ZWJ extend the grapheme to the star and the context scan
    // picked it as beh's joining neighbour, where HarfRust keeps them
    // apart and lets beh take its final form.
    #[test]
    fn matches_pinned_harfrust_for_bidi_regression_string() {
        for c in "\u{202d}\u{628}a\u{200d}\u{2605}\u{202c}".chars() {
            assert!(!is(c), "{:?} must not be Extended_Pictographic", c);
        }
    }

    // Spot checks on points Unicode 18 drops from Unicode 16 (0x2605,
    // 0x260D, 0x2616, 0x1F001, 0x1F10D, 0x1F1AE) and keeps (0xA9, 0x2614,
    // 0x1F600, 0x1FAFF) in the Extended_Pictographic set.
    #[test]
    fn matches_pinned_harfrust_on_boundary_points() {
        for &u in &[0x2605u32, 0x260D, 0x2616, 0x1F001, 0x1F10D, 0x1F1AE] {
            assert!(!is(char::from_u32(u).unwrap()), "U+{u:04X} must not be Extended_Pictographic");
        }
        for &u in &[0xA9u32, 0x2614, 0x1F600, 0x1FAFF] {
            assert!(is(char::from_u32(u).unwrap()), "U+{u:04X} must be Extended_Pictographic");
        }
    }
}
