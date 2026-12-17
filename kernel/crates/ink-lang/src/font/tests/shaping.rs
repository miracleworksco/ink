use super::*;

#[test]
fn a_line_is_shaped_as_harfbuzz_shapes_it() {
    let cases: serde_json::Value = serde_json::from_str(include_str!("../shaped.json")).unwrap();
    let mut d = load("").unwrap();
    for c in cases.as_array().unwrap() {
        let axes = c["axes"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.as_f64().unwrap())).collect();
        let s = Spec { key: c["font"].as_str().unwrap().to_string(), axes };
        let text = c["text"].as_str().unwrap();
        let font = d.shaper(&s).unwrap();
        let (placed, adv, n) = shape::shape(&font, &s.key, text).unwrap();
        let want = c["glyphs"].as_array().unwrap();
        let what = format!("{} {:?} {text:?}", s.key, s.axes);
        assert_eq!(placed.len(), want.len(), "{what}: {} glyphs, HarfBuzz {}", placed.len(), want.len());
        let (mut pen, mut clusters) = (0.0, Vec::new());
        for (p, w) in placed.iter().zip(want) {
            let w: Vec<&serde_json::Value> = w.as_array().unwrap().iter().collect();
            let num = |i: usize| w[i].as_f64().unwrap();
            if clusters.last() != Some(&num(4)) {
                clusters.push(num(4));
            }
            let got = (p.id as f64, p.x, p.y, p.cluster);
            assert_eq!(got, (num(0), pen + num(2), num(3), clusters.len() - 1), "{what}: glyph {}", w[5]);
            pen += num(1);
        }
        assert_eq!((adv, n), (pen, clusters.len()), "{what}");
    }
}

#[test]
fn a_line_of_both_directions_is_set_as_uax_9_orders_it() {
    let mut d = load("").unwrap();
    let s = spec("rounded", &[]);
    let font = d.shaper(&s).unwrap();
    let ids = |t: &str| shape::shape(&font, "rounded", t).map(|(p, _, _)| p.iter().map(|g| g.id).collect::<Vec<u16>>());
    let mut glyphs = |t: &str| t.chars().map(|c| d.with_face(&s, |f| Ok(f.glyph_index(c).unwrap())).unwrap()).collect::<Vec<u16>>();
    // Seen left to right; a bracket in a right-to-left run is its mirror (L4).
    for (t, seen) in [
        ("\u{5e9}\u{5dc}\u{5d5}\u{5dd}, \u{5d0}", "\u{5d0} ,\u{5dd}\u{5d5}\u{5dc}\u{5e9}"),
        ("Ab 12-3.", "Ab 12-3."),
        ("\u{5e9}\u{5dc}\u{5d5}\u{5dd} 123", "123 \u{5dd}\u{5d5}\u{5dc}\u{5e9}"),
        ("\u{5e9}\u{5dc}\u{5d5}\u{5dd} Ink", "Ink \u{5dd}\u{5d5}\u{5dc}\u{5e9}"),
        ("Ink \u{5e9}\u{5dc}\u{5d5}\u{5dd}", "Ink \u{5dd}\u{5d5}\u{5dc}\u{5e9}"),
        ("Ink \u{5e9}\u{5dc}\u{5d5}\u{5dd} 12!", "Ink 12 \u{5dd}\u{5d5}\u{5dc}\u{5e9}!"),
        ("\u{5d3}\u{5d9}\u{5e8}\u{5d4} 12, Ink box.", ".Ink box ,12 \u{5d4}\u{5e8}\u{5d9}\u{5d3}"),
        ("\u{5d0} (123)", "(123) \u{5d0}"),
        ("(\u{5d0})", "(\u{5d0})"),
        ("\u{5d0}(b)\u{5d1}", "\u{5d1}(b)\u{5d0}"),
        ("a \u{5d0}(\u{5d1})", "a (\u{5d1})\u{5d0}"),
        ("\u{5d0}\u{200f}12", "12\u{5d0}"),
        ("\u{5d0} Ink!\u{200e}", "Ink! \u{5d0}"),
        // Explicit embeddings, overrides and isolates (X1-X10) order the
        // text and draw nothing.
        ("\u{202e}Ink\u{202c}", "knI"),
        ("a\u{202b}1 2\u{202c}", "a2 1"),
        ("Ink\u{2067}!?\u{2069}", "Ink?!"),
        ("a \u{2068}\u{5d0}b\u{2069}", "a b\u{5d0}"),
        ("\u{5d0} \u{2066}a!\u{2069}", "a! \u{5d0}"),
        ("\u{5d0} a!", "!a \u{5d0}"),
        // An isolate's control or a mark of direction draws nothing but is
        // ordered with the rest (L2): it parts the runs on either side.
        ("a\u{2067}\u{5d0}\u{2069}\u{2067}\u{5d1}\u{2069}b", "a\u{5d0}\u{5d1}b"),
        ("a\u{5d0}\u{200e}\u{5d1}b", "a\u{5d0}\u{5d1}b"),
    ] {
        let want: Vec<u16> = glyphs(seen);
        let got = ids(t).unwrap_or_else(|e| panic!("{t:?}: {e}"));
        assert_eq!(got, want, "{t:?} seen as {seen:?}");
    }
    // A mark of direction (LRM, RLM, ALM) is no glyph and no cluster, so
    // adds no tracking, alone in a run or inside one.
    let set = |t: &str| shape::shape(&font, "rounded", t).map(|(p, a, n)| (p.iter().map(|g| (g.id, g.x.to_bits(), g.cluster)).collect::<Vec<_>>(), a.to_bits(), n)).unwrap();
    for (t, plain) in [
        ("\u{5d0}\u{200f}12", "\u{5d0}12"),
        ("a\u{200f}b", "ab"),
        ("a\u{200e}b", "ab"),
        ("a\u{61c}b", "ab"),
        ("\u{200f}", ""),
        ("\u{202a}ab\u{202c}", "ab"),
        ("\u{2066}abc\u{2069}", "abc"),
        ("a\u{202a}\u{2067}\u{2069}\u{202c}b", "ab"),
        ("\u{2067}\u{2069}\u{202e}\u{202c}", ""),
        ("\u{202d}\u{5d0}\u{5d1}\u{202c}", "\u{5d1}\u{5d0}"),
    ] {
        assert_eq!(set(t), set(plain), "{t:?}");
    }
    // A combining mark stays in its letter's cluster though its script is
    // another's.
    assert_eq!(shape::shape(&font, "rounded", "A\u{5b0}").unwrap().2, 1);
    assert_eq!(shape::shape(&font, "rounded", "").map(|(p, a, n)| (p.len(), a, n)), Ok((0, 0.0, 0)));
    for (t, says) in [("ab\u{2029}cd", "holds U+2029, the end of a paragraph"), ("\u{2067}a\u{2029}", "holds U+2029")] {
        let e = shape::shape(&font, "rounded", t).err().unwrap_or_default();
        assert!(e.contains(says), "{t:?}: {e}");
        assert!(!e.chars().any(|c| matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{2029}')), "{t:?}: {e:?}");
    }
    let sans = d.shaper(&spec("sans", &[])).unwrap();
    let e = shape::shape(&sans, "sans", "\u{5e9}\u{5dc}\u{5d5}\u{5dd}").err().unwrap_or_default();
    assert!(e.starts_with("font sans has no glyph for") && e.contains("(U+05"), "{e}");
}

#[test]
fn a_line_of_one_direction_is_shaped_whole_as_before() {
    let mut d = load("").unwrap();
    let font = d.shaper(&spec("rounded", &[])).unwrap();
    let arabic = harfrust::Font::new(include_bytes!("../testdata/arabic-context-stages.ttf").as_slice(), 0).unwrap();
    use harfrust::Direction::{LeftToRight as Ltr, RightToLeft as Rtl};
    for (f, t, dir) in [
        (&font, "office AV Wayfl", Ltr),
        (&font, "Ab 12-3.", Ltr),
        (&font, "12.5% (a) [b]", Ltr),
        (&font, "\u{5e9}\u{5dc}\u{5d5}\u{5dd}, \u{5d0} (\u{5d1}) !", Rtl),
        (&arabic, "\u{628}\u{62a}", Rtl),
    ] {
        let bits =
            |r: (Vec<shape::Placed>, f64, usize)| (r.0.iter().map(|g| (g.id, g.x.to_bits(), g.y.to_bits(), g.adv.to_bits(), g.cluster)).collect::<Vec<_>>(), r.1.to_bits(), r.2);
        let whole = bits(shape::shape_in(f, "f", t, dir, None).unwrap());
        assert_eq!(bits(shape::shape(f, "f", t).unwrap()), whole, "{t:?}");
    }
    let (placed, adv, n) = shape::shape(&arabic, "arabic", "\u{628}\u{62a}").unwrap();
    assert_eq!((placed.iter().map(|g| (g.id, g.x, g.cluster)).collect::<Vec<_>>(), adv, n), (vec![(4, 0.0, 0), (1, 600.0, 1)], 1200.0, 2));
}

// testdata/bidi.ttf's glyphs, in order (make-fonts-6.py).
const BIDI: [&str; 28] = [
    ".notdef",
    "space",
    "(",
    ")",
    "[",
    "]",
    "1",
    "2",
    "a",
    "b",
    "he.alef",
    "he.bet",
    "alef",
    "beh",
    "teh",
    "ar.one",
    "ar.two",
    "alef.fina",
    "beh.init",
    "beh.medi",
    "beh.fina",
    "teh.init",
    "teh.medi",
    "teh.fina",
    "he.sheva",
    "angleleft",
    "angleright",
    "copyright",
];

#[test]
fn each_run_is_shaped_in_its_own_script_and_direction() {
    let font = harfrust::Font::new(include_bytes!("../testdata/bidi.ttf").as_slice(), 0).unwrap();
    for (t, seen) in [
        ("\u{628}\u{62a}\u{627}", "alef.fina teh.medi beh.init"),
        ("\u{5d0} \u{628}\u{62a}\u{627}", "alef.fina teh.medi beh.init space he.alef"),
        ("\u{628}\u{62a} \u{5d0}", "he.alef space teh.fina beh.init"),
        ("\u{628}\u{62a} 12", "1 2 space teh.fina beh.init"),
        ("\u{628}\u{662}\u{661}", "ar.two ar.one beh"),
        ("\u{628}\u{62a} ab", "a b space teh.fina beh.init"),
        ("ab \u{628}\u{62a}", "a b space teh.fina beh.init"),
        ("ab \u{628}\u{62a} 12", "a b space 1 2 space teh.fina beh.init"),
        ("(\u{661})\u{662}", "( ar.one ) ar.two"),
        ("\u{628}(\u{62a})", "( teh ) beh"),
        ("\u{628} [a]", "[ a ] space beh"),
        ("\u{628}\u{200d}", "space beh.init"),
        // U+2329 and U+232A mirror by their canonical U+3008 and U+3009.
        ("a \u{5d0}\u{2329}\u{5d1}\u{232a}", "a space angleleft he.bet angleright he.alef"),
        ("a \u{5d0}\u{3008}\u{5d1}\u{3009}", "a space angleleft he.bet angleright he.alef"),
        ("a\u{2329}b\u{232a}", "a angleleft b angleright"),
        ("a\u{200f}b", "a b"),
        ("a\u{200e}b", "a b"),
        // Bidi level boundaries break Arabic joining (UAX #9 §3.5); same-level direction marks are transparent,
        // even across script boundaries with five marks after a ZWJ.
        ("\u{628}\u{200e}\u{200e}\u{200e}\u{200e}\u{200e}\u{62a}", "teh beh"),
        ("\u{628}\u{200f}\u{62a}", "teh.fina beh.init"),
        ("\u{628}\u{61c}\u{62a}", "teh.fina beh.init"),
        ("\u{5d0}\u{200d}\u{200f}\u{200f}\u{200f}\u{200f}\u{200f}\u{628}", "beh.fina space he.alef"),
        // Explicit controls draw nothing; an embedding of another level
        // breaks joining, and so does every isolate initiator and PDI, even
        // an empty isolate's of the same level (UAX #9 §3.5).
        ("\u{202e}ab\u{202c}", "b a"),
        ("a\u{2067}\u{628}\u{62a}\u{2069}b", "a teh.fina beh.init b"),
        ("\u{628}\u{202b}\u{62a}\u{202c}", "teh beh"),
        ("\u{628}\u{2067}\u{2069}\u{62a}", "teh beh"),
        ("\u{628}\u{2069}\u{62a}", "teh beh"),
        ("\u{628}\u{2067}\u{62a}", "teh beh"),
        ("\u{628}\u{2067}\u{2067}\u{2069}\u{2069}\u{62a}", "teh beh"),
        ("\u{628}\u{202a}\u{202c}\u{62a}", "teh.fina beh.init"),
        ("\u{2068}\u{5d0} a\u{2069} 1", "a space he.alef space 1"),
    ] {
        let (placed, adv, n) = shape::shape(&font, "bidi", t).unwrap_or_else(|e| panic!("{t:?}: {e}"));
        let names: Vec<&str> = placed.iter().map(|g| BIDI[g.id as usize]).collect();
        assert_eq!(names.join(" "), seen, "{t:?}");
        let xs: Vec<f64> = placed.iter().map(|g| g.x).collect();
        assert!(xs.windows(2).all(|w| w[1] >= w[0]) && adv == placed.iter().map(|g| g.adv).sum::<f64>(), "{t:?}: {xs:?} {adv}");
        let clusters: Vec<usize> = placed.iter().map(|g| g.cluster).collect();
        assert!(clusters.windows(2).all(|w| w[1] == w[0] || w[1] == w[0] + 1) && clusters.last().map_or(0, |c| c + 1) == n, "{t:?}: {clusters:?} {n}");
    }
    // A combining mark of another script stays on its letter, in its
    // cluster, and is transparent to joining: beh and teh join across six,
    // more than the shaper's five of context.
    for (t, seen, clusters) in [
        ("\u{628}\u{5b0}\u{5b0}\u{5b0}\u{5b0}\u{5b0}\u{5b0}\u{62a}", "teh.fina he.sheva he.sheva he.sheva he.sheva he.sheva he.sheva beh.init", vec![0, 1, 1, 1, 1, 1, 1, 1]),
        // A leading combining mark of another script inherits the run's resolved script so Arabic still joins.
        ("\u{5b0}\u{628}\u{62a}", "teh.fina beh.init he.sheva", vec![0, 1, 2]),
        ("a\u{5b0}", "a he.sheva", vec![0, 0]),
        // HarfRust clusters a visible combining mark with the mark of
        // direction before it: the LRM's glyph has no advance, but the
        // sheva stays in the output and keeps its tracking cluster.
        ("a\u{200e}\u{5b0}b", "a space he.sheva b", vec![0, 1, 1, 2]),
    ] {
        let (placed, _, n) = shape::shape(&font, "bidi", t).unwrap_or_else(|e| panic!("{t:?}: {e}"));
        let names: Vec<&str> = placed.iter().map(|g| BIDI[g.id as usize]).collect();
        assert_eq!(names.join(" "), seen, "{t:?}");
        assert_eq!((placed.iter().map(|g| g.cluster).collect::<Vec<_>>(), n), (clusters.clone(), clusters[clusters.len() - 1] + 1), "{t:?}");
    }
    // A joiner joins the letters beside it as written, though an embedding
    // or override sets them apart or an isolate's control is beside it:
    // leading its run it is their context only, adding no glyph or cluster.
    for (t, seen, n) in [
        ("\u{200d}\u{628}", "beh.fina", 1),
        ("\u{202b}\u{200d}\u{628}\u{202c}", "beh.fina", 1),
        ("\u{62a}\u{200d}\u{202b}\u{628}\u{202c}", "beh.fina space teh.init", 2),
        ("\u{628}\u{2067}\u{200d}\u{62a}\u{2069}", "teh.fina beh", 2),
        ("\u{200d}", "", 0),
        // Joining passes over a soft hyphen (Joining_Type T), however many.
        ("\u{200d}\u{ad}\u{ad}\u{ad}\u{ad}\u{ad}\u{628}", "beh.fina", 1),
        // A joiner trailing its run is in the cluster before it: no
        // tracking of its own.
        ("\u{62a}\u{200c}\u{202b}\u{628}\u{202c}", "beh space teh", 2),
        ("a\u{200c}b", "a space b", 2),
        // Set left to right, the shaper turns Arabic to shape it, a
        // grapheme at a time, and its context with it: a ZWJ is in the
        // grapheme of the character before it.
        ("\u{202d}\u{5d0}\u{200d}\u{628}\u{202c}", "space he.alef beh", 2),
        ("\u{202d}\u{200c}\u{200d}\u{628}\u{202c}", "beh", 1),
        ("\u{202d}\u{628}\u{200d}\u{200c}\u{5d0}\u{202c}", "space beh.init space he.alef", 2),
        ("\u{202d}\u{200d}\u{628}\u{202c}", "beh.init", 1),
        // ZWJ extends the grapheme to the Extended_Pictographic after it,
        // so the context scan must not stop before the pictographic: beh
        // sees the non-joining copyright sign as its neighbour and stays
        // isolated, as HarfRust shapes it inline.
        ("\u{202d}\u{628}a\u{200d}\u{a9}\u{202c}", "beh a space copyright", 2),
        // A mark of direction between a letter and a joiner holds the
        // grapheme boundary the shaper reads when it turns the run: dropping
        // it would let the joiner cross the letter and change its form.
        ("\u{202d}\u{628}\u{200e}\u{200d}\u{202c}", "beh.fina", 1),
        // HarfRust keeps ZWNJ in its own grapheme (only an
        // Extended_Pictographic extends the one ZWJ opens), so the ZWJ
        // next to beh after reversal still joins and beh takes its final
        // form.
        ("\u{202d}\u{628}a\u{200d}\u{200c}\u{202c}", "beh.fina a space space", 2),
        // The context scan holds a same-level mark of direction as a
        // grapheme boundary across a script boundary too, so beh sees
        // the Latin letter rather than the joiner past the LRM and stays
        // isolated.
        ("\u{202d}\u{628}a\u{200e}\u{200d}\u{202c}", "beh a", 2),
    ] {
        let (placed, _, got) = shape::shape(&font, "bidi", t).unwrap_or_else(|e| panic!("{t:?}: {e}"));
        let names: Vec<&str> = placed.iter().map(|g| BIDI[g.id as usize]).collect();
        assert_eq!((names.join(" "), got), (seen.to_string(), n), "{t:?}");
    }
    // ... as HarfRust shapes beh with the text around it in one buffer.
    let sf = harfrust::ShaperFont::new(&font);
    let inline = |t: &str, dir: harfrust::Direction| {
        let mut buf = harfrust::Buffer::new();
        buf.push_str(t);
        buf.set_script(Some(harfrust::Script::ARABIC));
        buf.set_direction(dir);
        harfrust::shape(&sf, &mut buf, harfrust::ShapeOptions::new()).unwrap();
        buf.glyph_infos().iter().map(|g| BIDI[g.glyph_id as usize]).filter(|g| g.starts_with("beh")).collect::<Vec<_>>()
    };
    use harfrust::Direction::*;
    for (t, dir, beh) in [
        ("\u{5d0}\u{200d}\u{628}", LeftToRight, "beh"),
        ("\u{200c}\u{200d}\u{628}", LeftToRight, "beh"),
        ("\u{628}\u{200d}\u{200c}\u{5d0}", LeftToRight, "beh.init"),
        ("\u{200d}\u{628}", LeftToRight, "beh.init"),
        ("\u{200d}\u{ad}\u{ad}\u{ad}\u{ad}\u{ad}\u{628}", RightToLeft, "beh.fina"),
        ("\u{62a}\u{200c}\u{628}", RightToLeft, "beh"),
        // ZWJ + Extended_Pictographic stays with the letter before ZWJ, so
        // beh across the group is isolated from the copyright sign.
        ("\u{628}a\u{200d}\u{a9}", LeftToRight, "beh"),
        // U+2605 BLACK STAR is Extended_Pictographic in Unicode 16 but not
        // in Unicode 18 (what pinned harfrust 0.15.0 uses), so ZWJ does
        // not extend the grapheme to the star: beh takes its final form,
        // matching HarfRust's inline shaping, rather than staying
        // isolated as it did under the stale table.
        ("\u{628}a\u{200d}\u{2605}", LeftToRight, "beh.fina"),
        // LRM splits the grapheme between beh and ZWJ, so beh connects to
        // ZWJ as a final.
        ("\u{628}\u{200e}\u{200d}", LeftToRight, "beh.fina"),
        // ZWNJ is its own grapheme after ZWJ (ZWJ only extends to
        // Extended_Pictographic), so the ZWJ sits next to beh after
        // reversal and beh takes its final form.
        ("\u{628}a\u{200d}\u{200c}", LeftToRight, "beh.fina"),
        // LRM between a and ZWJ puts ZWJ in a grapheme with LRM, so the
        // Latin letter is beh's neighbour after reversal and beh stays
        // isolated.
        ("\u{628}a\u{200e}\u{200d}", LeftToRight, "beh"),
    ] {
        assert_eq!(inline(t, dir), [beh], "{t:?}");
    }
    // Legacy mirror preserved: a font covering only U+232A (no U+2329, U+3008, or U+3009) mirrors U+2329 directly to U+232A.
    let mut legacy_bytes = include_bytes!("../testdata/bidi.ttf").to_vec();
    assert_eq!(&legacy_bytes[526..528], &0x3009u16.to_be_bytes());
    assert_eq!(&legacy_bytes[556..558], &0x3008u16.to_be_bytes());
    legacy_bytes[526..528].copy_from_slice(&0x232au16.to_be_bytes());
    legacy_bytes[556..558].copy_from_slice(&0x232au16.to_be_bytes());
    let delta = (26i32 - 0x232ai32) as i16;
    legacy_bytes[584..586].copy_from_slice(&delta.to_be_bytes());
    let legacy = harfrust::Font::new(legacy_bytes, 0).unwrap();
    let sf = harfrust::ShaperFont::new(&legacy);
    assert!(sf.nominal_glyph(0x232a).is_some() && [0x2329, 0x3008, 0x3009].iter().all(|&c| sf.nominal_glyph(c).is_none()));
    let (placed, _, _) = shape::shape(&legacy, "legacy", "\u{5d0}\u{2329}").unwrap();
    let names: Vec<&str> = placed.iter().map(|g| BIDI[g.id as usize]).collect();
    assert_eq!(names.join(" "), "angleright he.alef");
}

/// The calling thread's CPU time, s: what shaping costs on this thread alone. Wall time
/// counts the time a loaded machine kept it waiting, which a test run all at once does.
#[cfg(all(any(target_os = "linux", target_os = "macos"), target_pointer_width = "64"))]
fn thread_seconds() -> f64 {
    #[repr(C)]
    struct Timespec {
        sec: i64,
        nsec: i64,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: i32, t: *mut Timespec) -> i32;
    }
    const THREAD_CPUTIME: i32 = if cfg!(target_os = "macos") { 16 } else { 3 };
    let mut t = Timespec { sec: 0, nsec: 0 };
    // SAFETY: writes the calling thread's CPU clock into `t`, a C timespec on a 64-bit target.
    assert_eq!(unsafe { clock_gettime(THREAD_CPUTIME, &mut t) }, 0, "the thread's CPU clock");
    t.sec as f64 + t.nsec as f64 * 1e-9
}

#[cfg(not(all(any(target_os = "linux", target_os = "macos"), target_pointer_width = "64")))]
fn thread_seconds() -> f64 {
    use std::sync::OnceLock;
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()
}

/// The least time of five to shape `text(k)` and of five to shape `text(4k)`, taken in
/// turn, so whatever slows the machine slows both.
fn shaping_times(text: impl Fn(usize) -> String, k: usize) -> (f64, f64) {
    let font = harfrust::Font::new(include_bytes!("../testdata/bidi.ttf").as_slice(), 0).unwrap();
    let (short, long) = (text(k), text(4 * k));
    let time = |t: &str, pairs: usize| {
        let at = thread_seconds();
        let (placed, _, n) = shape::shape(&font, "bidi", t).unwrap();
        assert_eq!((placed.len(), n), (2 * pairs, 2 * pairs));
        thread_seconds() - at
    };
    (0..5).fold((f64::MAX, f64::MAX), |(s, l), _| (s.min(time(&short, k)), l.min(time(&long, 4 * k))))
}

// Each run reads five characters of context a side, so a line of a run a
// letter (Latin and Arabic in turn, under RLO) is shaped in time linear in
// its length: four times the letters, about four times the time (sixteen,
// were each run to read the whole line).
#[test]
fn a_line_is_shaped_in_time_linear_in_its_length() {
    let (short, long) = shaping_times(|k| format!("\u{202e}{}\u{202c}", "a\u{628}".repeat(k)), 1500);
    assert!(long < 10.0 * short, "1,500 pairs in {short}s, 6,000 in {long}s");
    // One long run of distinct clusters exercises the cluster accounting
    // inside a single shape: four times the letters, about four times the
    // time, as cluster accounting is linear too.
    let (short, long) = shaping_times(|k| "\u{628}\u{62a}".repeat(k), 1500);
    assert!(long < 10.0 * short, "one run: 1,500 pairs in {short}s, 6,000 in {long}s");
}

#[test]
fn lettering_sets_a_line_of_both_directions() {
    let src = "(import \"std\")\n(def L (lettering \"\u{5e9}\u{5dc}\u{5d5}\u{5dd} (123) Ink\" (font \"rounded\") 7))\n\
               (def ids (map (lambda (g) (get (nth g 3) \"glyph\")) (nth L 2)))\n(def xs (map (lambda (g) (nth g 1)) (nth L 2)))\n";
    let mut d = load(src).unwrap_or_else(|e| panic!("{}", e.message));
    let s = spec("rounded", &[]);
    let want: Vec<f64> = "Ink (123) \u{5dd}\u{5d5}\u{5dc}\u{5e9}".chars().map(|c| gid(&mut d, &s, c) as f64).collect();
    assert_eq!(nums(&d, "ids"), want);
    let xs = nums(&d, "xs");
    assert!(xs.windows(2).all(|w| w[1] > w[0]), "{xs:?}");
}

#[test]
fn a_mark_of_direction_adds_no_tracking() {
    let src = "(import \"std\")\n(def F (font \"rounded\"))\n(fn ln (t) (nth (glyph-run F t) 0))\n(fn w (t k) (nth (lettering-line (ln t) 1 k) 1))\n\
               (def ab (vec (w \"ab\" 0.5) (nth (ln \"ab\") 2) (w \"ab\" 0)))\n\
               (def rlm (vec (w \"a\u{200f}b\" 0.5) (nth (ln \"a\u{200f}b\") 2) (w \"a\u{200f}b\" 0)))\n\
               (def lrm (vec (w \"a\u{200e}b\" 0.5) (nth (ln \"a\u{200e}b\") 2) (w \"a\u{200e}b\" 0)))\n";
    let d = load(src).unwrap_or_else(|e| panic!("{}", e.message));
    let ab = nums(&d, "ab");
    assert_eq!(ab[1], 2.0);
    assert!((ab[0] - ab[2] - 0.5).abs() < 1e-12, "one gap of tracking: {ab:?}");
    assert_eq!(nums(&d, "rlm"), ab);
    assert_eq!(nums(&d, "lrm"), ab);
}

#[test]
fn a_line_resolves_as_uax_9_resolves_it() {
    use bidi::Class::*;
    use harfrust::Direction::{LeftToRight as Ltr, RightToLeft as Rtl};
    for (c, k) in [
        ('\u{7c0}', R),
        ('\u{1e950}', R),
        ('\u{10c80}', R),
        ('\u{5d0}', R),
        ('\u{61b}', AL),
        ('\u{61f}', AL),
        ('\u{640}', AL),
        ('\u{b5}', L),
        ('\u{211d}', L),
        ('\u{2113}', L),
        ('\u{bd}', ON),
        ('\u{2460}', ON),
        ('\u{66b}', AN),
        ('\u{66c}', AN),
        ('\u{661}', AN),
        ('\u{66a}', ET),
        ('\u{609}', ET),
        ('\u{5b0}', NSM),
        ('\u{200d}', BN),
        ('\u{202a}', LRE),
        ('\u{202c}', PDF),
        ('\u{202e}', RLO),
        ('\u{2068}', FSI),
        ('\u{2069}', PDI),
        ('\u{2029}', B),
        ('a', L),
        ('1', EN),
    ] {
        assert_eq!(bidi::class(c), k, "U+{:04X}", c as u32);
    }
    let dir = |t: &str| shape::direction(t).unwrap();
    for (t, want) in [
        ("A\u{5b0}", Some(Ltr)),
        ("\u{661}\u{662}\u{66b}\u{663}\u{664}", Some(Ltr)),
        ("\u{661}\u{66c}\u{660}\u{660}\u{660}", Some(Ltr)),
        ("\u{665}\u{660}\u{66a}", Some(Ltr)),
        ("12.5%", Some(Ltr)),
        ("(\u{661})\u{662}", Some(Ltr)),
        ("\u{61f}!", Some(Rtl)),
        ("\u{61b}\u{61f}", Some(Rtl)),
        ("\u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{bd}", Some(Rtl)),
        ("\u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{2460} ", Some(Rtl)),
        ("\u{7ca}\u{7cb}\u{7c1}\u{7c2}", Some(Rtl)),
        ("\u{1e900}\u{1e922}\u{1e951}", Some(Rtl)),
        ("\u{10c80}\u{10c81}", Some(Rtl)),
        ("A\u{61b}\u{61f}B", None),
        ("\u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{211d}", None),
        ("\u{661}+\u{662}", None),
    ] {
        assert_eq!(dir(t), want, "{t:?}");
    }
    // N0: a bracket pair takes the direction inside it, or the text before
    // it where that runs the same way; unpaired brackets are neutrals.
    for (t, want) in [
        ("(\u{661})\u{662}", vec![0, 2, 0, 2]),
        ("a \u{5d0}(\u{5d1})", vec![0, 0, 1, 1, 1, 1]),
        ("a \u{5d0}(\u{5d1}]", vec![0, 0, 1, 1, 1, 0]),
        ("a \u{5d0}([\u{5d1}])", vec![0, 0, 1, 1, 1, 1, 1, 1]),
        ("\u{5d0} (a [b])", vec![1, 1, 1, 2, 2, 2, 2, 2, 1]),
        ("a \u{5d0}(\u{5d1})\u{301} b", vec![0, 0, 1, 1, 1, 1, 1, 0, 0]),
        ("a \u{5d0}\u{2329}\u{5d1}\u{3009}", vec![0, 0, 1, 1, 1, 1]),
        ("\u{5d0}\u{200d}a", vec![1, 1, 2]),
    ] {
        assert_eq!(bidi::levels(t, None), want, "{t:?}");
    }
    // BD16: a 64th bracket opening stops pairing, and no pair found so far
    // stands, so a's ) is a neutral between Hebrew and Latin.
    let t = format!("a \u{5d0}(\u{5d1}){}a", "(".repeat(64));
    let lv = bidi::levels(&t, None);
    assert_eq!((lv[3], lv[5]), (1, 0), "{lv:?}");
    let t = format!("a \u{5d0}(\u{5d1}){}a", "(".repeat(62));
    assert_eq!(bidi::levels(&t, None)[3..6], [1, 1, 1]);
    // X1-X8: embeddings, overrides and isolates (a character X9 removes at
    // the level before it).
    for (t, para, want) in [
        ("a\u{202b}1 2\u{202c}c", None, vec![0, 0, 2, 1, 2, 2, 0]),
        ("\u{202e}ab\u{202c}", None, vec![0, 1, 1, 1]),
        ("a\u{2067}b\u{202a}c\u{2069}d", None, vec![0, 0, 2, 2, 2, 0, 0]),
        // An unmatched PDF or PDI does nothing; a PDF does not close an isolate.
        ("a\u{202c}\u{5d0}", None, vec![0, 0, 1]),
        ("\u{5d0}\u{2069}a", None, vec![1, 1, 2]),
        ("\u{2067}a\u{202c}b\u{2069}c", None, vec![0, 2, 2, 2, 0, 0]),
        // P2-P3 pass over isolates; an FSI looks only to its PDI, past any
        // isolate inside.
        ("\u{2068}\u{5d0}\u{2069}a", None, vec![0, 1, 0, 0]),
        ("\u{2068}a\u{2069}\u{5d0}", None, vec![1, 2, 1, 1]),
        ("\u{2068}!\u{2069}\u{5d0}", None, vec![1, 2, 1, 1]),
        ("\u{2068}\u{2066}a\u{2069}\u{5d0}\u{2069}b", None, vec![0, 1, 2, 1, 1, 0, 0]),
        // An unclosed isolate runs to the end, its content unseen by P2.
        ("\u{2067}a\u{5d0}", None, vec![0, 2, 1]),
        // L1: whitespace and isolate controls at the end, with removed
        // characters among them, at the paragraph's level.
        ("a \u{2067}\u{5d0} \u{2069} ", None, vec![0, 0, 0, 1, 0, 0, 0]),
        ("a \u{202b}\u{5d0} \u{202c}", None, vec![0, 0, 0, 1, 0, 0]),
        ("\u{5d0}\u{2066}a \u{2069}\u{5d1}", Some(1), vec![1, 1, 2, 2, 1, 1]),
    ] {
        assert_eq!(bidi::levels(t, para), want, "{t:?}");
    }
    // BD2: 125 levels deep at most. An embedding past it is counted, and its
    // PDF closes nothing; an isolate past it counts what opens inside it as
    // nothing, so its PDF closes the embedding before.
    let deep = "\u{202a}".repeat(62) + "\u{202b}";
    let lv = bidi::levels(&format!("{deep}\u{202a}a\u{202c}\u{202c}b"), Some(0));
    assert_eq!((lv[64], lv[67]), (126, 124));
    let lv = bidi::levels(&format!("{deep}\u{2067}\u{202a}a\u{2069}\u{202c}b"), Some(0));
    assert_eq!((lv[63], lv[65], lv[66], lv[68]), (125, 126, 125, 124));
    // Past it, an embedding that would fit (125) is counted too.
    let lv = bidi::levels(&format!("{}\u{202b}a", "\u{202a}".repeat(63)), Some(0));
    assert_eq!(lv[64], 124);
    assert_eq!(bidi::visual(&[0, 0, 1, 1, 2, 2, 1, 0]), [0, 1, 6, 4, 5, 3, 2, 7]);
    assert_eq!(bidi::visual(&[2, 2, 2]), [0, 1, 2]);
    assert_eq!(bidi::visual(&[1, 2, 1]), [2, 1, 0]);
    assert_eq!(bidi::visual(&[]), Vec::<usize>::new());
}

// Unicode's own cases (bidi/conformance.py): each character's level and the
// order they are seen in.
#[test]
fn a_line_resolves_as_bidi_character_test_resolves_it() {
    let mut lines = include_str!("../bidi/conformance.txt").lines();
    let names: Vec<char> = lines.next().unwrap().split(' ').map(|h| char::from_u32(u32::from_str_radix(h, 16).unwrap()).unwrap()).collect();
    let mut n = 0;
    for line in lines {
        let f: Vec<&str> = line.split(' ').collect();
        let text: String = f[1].chars().map(|c| names[c as usize - 0x21]).collect();
        let para = match f[0] {
            "2" => None,
            p => Some(p.parse::<u8>().unwrap()),
        };
        let lv = bidi::levels(&text, para);
        let kept: Vec<usize> = f[2].chars().enumerate().filter(|&(_, l)| l != 'x').map(|(i, _)| i).collect();
        let got: String = text.chars().zip(&lv).map(|(c, &l)| if bidi::removed(bidi::class(c)) { 'x' } else { char::from(b'0' + l) }).collect();
        assert_eq!(got, f[2], "{text:?} at {para:?}");
        let order: Vec<usize> = f.get(3).map_or("", |o| o).chars().map(|c| c as usize - 0x30).collect();
        assert_eq!(bidi::visual(&kept.iter().map(|&i| lv[i]).collect::<Vec<u8>>()).iter().map(|&k| kept[k]).collect::<Vec<_>>(), order, "{text:?} at {para:?}");
        n += 1;
    }
    assert_eq!(n, 17210);
}

#[test]
fn a_pair_kerns_in_the_direction_it_runs() {
    let gpos = harfrust::Font::new(include_bytes!("../testdata/kern-gpos.ttf").as_slice(), 0).unwrap();
    let drawn = |t: &str| shape::shape(&gpos, "kern-gpos", t).unwrap().0.iter().map(|g| (g.id, g.x)).collect::<Vec<_>>();
    let (alef, bet, gimel) = (3, 4, 5);
    assert_eq!(drawn("\u{5d0}\u{5d1}"), [(bet, 0.0), (alef, 500.0)]);
    assert_eq!(drawn("\u{5d0}\u{5d2}"), [(gimel, 0.0), (alef, 530.0)]);
    assert_eq!(drawn("\u{5d1}\u{5d0}"), [(alef, 0.0), (bet, 600.0)]);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/font/testdata");
    let kern = |f: &str, a: u32, b: u32| {
        let src = format!("(def k (get (glyph-metrics (font \"{f}.ttf\") {a} {b}) \"kern\"))\n");
        let d = Doc::load_str_in(&CORE, &src, "t", &dir, &[]).unwrap_or_else(|e| panic!("{f} {a} {b}: {}", e.message));
        num(&d, "k")
    };
    assert_eq!(kern("kern-gpos", 97, 98), -0.05);
    assert_eq!(kern("kern-gpos", 0x5d0, 0x5d1), -0.1);
    assert_eq!(kern("kern-gpos", 0x5d0, 0x5d2), -0.07);
    assert_eq!(kern("kern-gpos", 0x5d1, 0x5d0), 0.0);
    assert_eq!(kern("kern-gpos", 0x5d0, 97), 0.0);
    assert_eq!(kern("kern-gpos", 97, 0x5d0), 0.0);
    assert_eq!(kern("kern-legacy", 97, 98), -0.03);
    // U+0600, a format character, draws (as b, here): it kerns.
    assert_eq!(kern("kern-gpos", 97, 0x600), -0.05);
    // A ZWJ turns beh final (advancing 700, not 600), which is no kerning:
    // there is one drawn character, not two.
    let joining = harfrust::Font::new(include_bytes!("../testdata/joining.ttf").as_slice(), 0).unwrap();
    let (placed, adv, n) = shape::shape(&joining, "joining", "\u{200d}\u{628}").unwrap();
    assert_eq!((placed.len(), adv, n), (1, 700.0, 1));
    assert_eq!(kern("joining", 0x200d, 0x628), 0.0);
    assert_eq!(kern("joining", 0x628, 0x200d), 0.0);
    let d = load("(def ff (get (glyph-metrics (font \"serif\" (wght 300)) 102 102) \"kern\"))\n").unwrap();
    assert_eq!(num(&d, "ff"), 0.0);
}

#[test]
fn lettering_sets_ligatures_and_accents_as_the_font_does() {
    let src = "(import \"std\")\n(def office (len (nth (lettering \"office\" (font \"sans\") 7) 2)))\n\
               (def F (font \"rounded\" (wght 700) (wdth 75)))\n(def k (/ 1 (get F \"cap-height\")))\n\
               (fn xs (t) (map (lambda (g) (/ (- (nth g 1) (nth (nth (nth (lettering-styled t F 1 0 1 0) 2) 0) 1)) k)) (nth (lettering-styled t F 1 0 1 0) 2)))\n\
               (def composed (xs \"na\u{ef}ve\"))\n(def combining (xs \"nai\u{308}ve\"))\n";
    let d = load(src).unwrap();
    let nums = |n: &str| -> Vec<f64> {
        match d.def(n) {
            Some(Value::Field(f, _)) => vec![d.g.as_const(*f).unwrap()],
            Some(Value::Vec(v)) => v.iter().map(|x| if let Value::Field(f, _) = x { (d.g.as_const(*f).unwrap() * 1e6).round() / 1e3 } else { panic!() }).collect(),
            v => panic!("{n}: {v:?}"),
        }
    };
    assert_eq!(nums("office"), vec![4.0]);
    assert_eq!(nums("composed"), vec![0.0, 497.0, 998.0, 1249.0, 1753.0]);
    assert_eq!(nums("combining"), nums("composed"));
}

// Joining passes over a character (transparent) just where HarfRust's
// Arabic shaper does: beh after beh and it joins, beh after it alone does
// not (as it does after a character that joins of itself, ZWJ or tatweel).
#[test]
fn joining_passes_over_what_harfrust_passes_over() {
    use unicode_properties::{GeneralCategory::*, UnicodeGeneralCategory};
    let font = harfrust::Font::new(include_bytes!("../testdata/bidi.ttf").as_slice(), 0).unwrap();
    let sf = harfrust::ShaperFont::new(&font);
    let joins = |pre: &str| {
        let mut buf = harfrust::Buffer::new();
        buf.push_str("\u{628}");
        buf.set_pre_context(pre);
        buf.set_script(Some(harfrust::Script::ARABIC));
        buf.set_direction(harfrust::Direction::RightToLeft);
        harfrust::shape(&sf, &mut buf, harfrust::ShapeOptions::new()).unwrap();
        BIDI[buf.glyph_infos()[0].glyph_id as usize] == "beh.fina"
    };
    let mut n = 0;
    for c in (0..0x110000).filter_map(char::from_u32) {
        if matches!(c.general_category(), NonspacingMark | SpacingMark | EnclosingMark | Format | ModifierLetter) {
            let passed = joins(&format!("\u{628}{c}")) && !joins(&c.to_string());
            assert_eq!(shape::transparent(c), passed, "U+{:04X}", c as u32);
            n += passed as usize;
        }
    }
    assert!(n > 2000, "{n}");
}

#[test]
fn paragraph_breaks_reset_direction_and_preserve_empty_lines() {
    let mut d = load("").unwrap();
    let s = spec("rounded", &[]);
    let (a, b) = (gid(&mut d, &s, 'a'), gid(&mut d, &s, 'b'));
    d.glyph_reach(&s, "ab\r\n\u{85}\u{2029}").unwrap();
    for sep in ["\n", "\r", "\r\n", "\u{1c}", "\u{1d}", "\u{1e}", "\u{85}", "\u{2029}"] {
        // An unclosed right-to-left override ends at the first break.
        let text = format!("\u{202e}ab{sep}{sep}ab{sep}");
        let Value::Vec(lines) = d.glyph_run(&s, &text).unwrap() else { panic!() };
        let ids: Vec<Vec<u16>> = lines
            .iter()
            .map(|line| {
                let Value::Vec(line) = line else { panic!() };
                let Value::Vec(glyphs) = &line[0] else { panic!() };
                glyphs
                    .iter()
                    .map(|g| {
                        let Value::Vec(g) = g else { panic!() };
                        let Value::Data(m) = &g[1] else { panic!() };
                        m.value()["glyph"].as_u64().unwrap() as u16
                    })
                    .collect()
            })
            .collect();
        assert_eq!(ids, [vec![b, a], vec![], vec![a, b], vec![]], "{sep:?}");
    }
}
