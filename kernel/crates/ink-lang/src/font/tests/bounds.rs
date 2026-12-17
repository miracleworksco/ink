use super::*;

#[test]
fn lettering_max_bounds_every_line_its_characters_make() {
    let sets = [("sans", "office AVTWayfl\u{ef}\u{e9}"), ("script", "Grace Lovelaffi\u{eb}"), ("serif", "affluent Zo\u{eb}"), ("rounded", "office na\u{ef}veQ")];
    let mut seed = 12345u64;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    for (font, chars) in sets {
        let cs: Vec<char> = chars.chars().collect();
        let mut src = format!("(import \"std\")\n(def F (font \"{font}\"))\n");
        let mut lines = Vec::new();
        for (ti, t) in [0.0, 0.1, -0.05].into_iter().enumerate() {
            src += &format!("(def m{ti} (lettering-max \"{chars}\" 6 F 1 {t}))\n");
            for i in 0..60 {
                let line: String = (0..1 + next(6)).map(|_| cs[next(cs.len())]).collect();
                if line.trim().is_empty() {
                    continue;
                }
                src += &format!("(def b{ti}x{i} (lettering-box (lettering-styled \"{line}\" F 1 {t} 1 0)))\n");
                lines.push((ti, i, line));
            }
        }
        let d = load(&src).unwrap_or_else(|e| panic!("{font}: {}", e.message));
        for (ti, i, line) in lines {
            let (m, b) = (nums(&d, &format!("m{ti}")), nums(&d, &format!("b{ti}x{i}")));
            assert!(within_bound(&b, &m), "{font} {line:?} tracking #{ti}: box {b:?} outside the bound {m:?}");
        }
    }
}

// A control of direction draws nothing, so needs no glyph: it orders the
// lines bounded, not what bounds them.
#[test]
fn lettering_max_passes_over_controls_of_direction() {
    let controls = "\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}\u{200e}\u{200f}\u{61c}";
    let mut src = format!("(import \"std\")\n(def F (font \"rounded\"))\n(def m (lettering-max \"office{controls}\" 6 F 1 0))\n(def p (lettering-max \"office\" 6 F 1 0))\n");
    let lines = ["\u{202e}of\u{202c}\u{2067}fi\u{2069}ce", "\u{2066}\u{2069}offi", "o\u{202b}ff\u{202c}\u{200f}ic"];
    for (i, t) in lines.iter().enumerate() {
        src += &format!("(def b{i} (lettering-box (lettering-styled \"{t}\" F 1 0 1 0)))\n");
    }
    let d = load(&src).unwrap_or_else(|e| panic!("{}", e.message));
    let m = nums(&d, "m");
    assert_eq!(m, nums(&d, "p"));
    for (i, t) in lines.iter().enumerate() {
        let b = nums(&d, &format!("b{i}"));
        assert!(within_bound(&b, &m), "{t:?}: box {b:?} outside the bound {m:?}");
    }
}

#[test]
fn lettering_max_refuses_what_it_cannot_bound() {
    let e = load_error;
    let m = e("(import \"std\")\n(def m (lettering-max \"ae\u{301}\" 4 (font \"sans\") 1 0))");
    assert!(m.contains("U+0301") && m.contains("combining mark"), "{m}");
    let m = e("(import \"std\")\n(def m (lettering-max \"a\u{1c4}\" 4 (font \"sans\") 1 0))");
    assert!(m.contains("(U+01C4) sets as 2 glyphs"), "{m}");
}

// Crafted fonts in testdata/ (make-fonts*.py).
const REPRODUCERS: &[(&str, &str, &str, usize, &str, Option<&str>)] = &[
    ("arabic-context-stages", "", "\u{628}\u{62a}", 2, "\u{628}\u{62a}", Some("its own shaping rules")),
    ("arabic-context-stages2", "", "\u{628}\u{62a}", 2, "\u{628}\u{62a}", Some("its own shaping rules")),
    ("arabic-ligature-stages", "", "\u{628}\u{62a}", 2, "\u{628}\u{62a}", Some("its own shaping rules")),
    ("arabic-stages", "", "\u{628}", 1, "\u{628}", Some("its own shaping rules")),
    ("hangul", "", "\u{1100}\u{1161}", 2, "\u{1100}\u{1161}", Some("its own shaping rules")),
    ("required", "", "ab", 2, "ab", None),
    ("required-context", "", "ab", 2, "ab", None),
    ("stages", "", "ab", 2, "ab", None),
    ("variation", "(wght 900)", "a", 1, "a", None),
    ("repeated", "", "a", 1, "a", Some("positions glyphs by context")),
    ("avar2", "(wght 650)", "a", 1, "a", None),
    ("deep-context", "", "ab", 8, "aaaaaaab", Some("positions glyphs by context")),
    ("fractional", "(wght 650)", "a", 1, "a", None),
    ("gpos-variation", "(wght 650)", "a", 1, "a", None),
    ("large-glyph", "", "a", 1, "a", None),
    ("mort", "", "ab", 2, "ab", Some("has a mort table")),
    ("nested", "", "ab", 8, "aaaaaaab", Some("positions glyphs by context")),
    ("nested-skip", "", "ab", 7, "aaaaaab", Some("positions glyphs by context")),
    ("shared-stages", "", "ab", 2, "ab", None),
    ("split", "", "x", 1, "x", Some("sets as 3 glyphs")),
    ("stages-required", "", "ab", 2, "ab", None),
    ("gdef11", "(wght 900)", "ab", 2, "ab", Some("GDEF table of version 1.1")),
    ("gdef14", "(wght 900)", "ab", 2, "ab", Some("GDEF table of version 1.4")),
    ("gpos-long", "(wght 900)", "ab", 4, "abab", None),
    ("gpos-long-avar11", "(wght 650)", "ab", 4, "abab", None),
    ("gpos-normalization", "(wght 650.02)", "ab", 2, "ab", None),
    ("gpos-scalar", "(wght 650)", "a", 1, "a", None),
    ("gpos-small", "(wght 900)", "ab", 4, "abab", None),
    ("gpos-small-avar11", "(wght 650)", "ab", 4, "ab", None),
    ("gpos-wide", "", "ab", 2, "ab", Some("type 1, format 3, not read here")),
    ("gpos-wide-context", "", "ab", 2, "ab", Some("positions glyphs by context")),
    ("gsub-wide", "", "ab", 2, "ab", Some("type 2, format 2, not read here")),
    ("hvar11", "(wght 900)", "ab", 2, "ab", None),
    ("hvar-negative", "(wght 900)", "ab", 4, "abab", None),
    ("hvar-normalization", "(wght 650.02)", "ab", 2, "ab", None),
    ("hvar-overflow", "(wght 900)", "ab", 4, "abab", None),
    ("gpos-float-16777217", "(wght 900)", "a", 1, "a", None),
    ("gpos-float-16777219", "(wght 900)", "a", 1, "a", None),
    ("gpos-float--16777217", "(wght 900)", "a", 1, "a", None),
    ("gpos-float--16777219", "(wght 900)", "a", 1, "a", None),
    ("gpos-float-33554435", "(wght 900)", "a", 1, "a", None),
    ("gpos-float--33554435", "(wght 900)", "a", 1, "a", None),
    ("hvar-float-67108865", "(wght 650)", "ab", 4, "abab", None),
    ("hvar-float-67108869", "(wght 650)", "ab", 4, "abab", None),
    ("hvar-float-67108873", "(wght 650)", "ab", 4, "abab", None),
    ("hvar-float-134217739", "(wght 650)", "ab", 4, "abab", None),
];

#[test]
fn every_crafted_font_is_bounded_or_refused() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/font/testdata");
    for &(f, axes, chars, n, text, refused) in REPRODUCERS {
        let font = format!("(import \"std\")\n(def F (font \"{f}.ttf\" {axes}))\n");
        let line = format!("{font}(def b (lettering-box (lettering-styled \"{text}\" F 1 0 1 0)))\n");
        let d = Doc::load_str_in(&CORE, &line, "t", &dir, &[]).unwrap_or_else(|e| panic!("{f}: the line is not set: {}", e.message));
        let b = nums(&d, "b");
        match Doc::load_str_in(&CORE, &format!("{font}(def m (lettering-max \"{chars}\" {n} F 1 0))\n"), "t", &dir, &[]) {
            Ok(dm) => {
                assert!(refused.is_none(), "{f}: bounded, not refused ({refused:?})");
                let m = nums(&dm, "m");
                assert!(within_bound(&b, &m), "{f} {text:?}: box {b:?} outside the bound {m:?}");
            }
            Err(e) => {
                let why = refused.unwrap_or_else(|| panic!("{f}: refused: {}", e.message));
                assert!(e.message.contains(why) && e.message.contains("name the texts to check as cases"), "{f}: {}", e.message);
            }
        }
    }
}
