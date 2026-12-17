use super::bidi;
use super::ext_pict;
use std::collections::HashMap;
use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

type R<T> = Result<T, String>;

pub(super) struct Placed {
    pub id: u16,
    pub x: f64,
    pub y: f64,
    pub adv: f64,
    pub cluster: usize,
}

// What a character is to shaping, once bidi::levels has its level.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    // An isolate initiator or PDI: no glyph, and joining and context break
    // at it, even an empty isolate's (UAX #9 §3.5).
    Isolate,
    // An embedding, override or PDF: no glyph and no level (X9), passed over.
    Embedding,
    // LRM, RLM or ALM: no glyph, but a level, so context ends where it
    // takes another.
    Mark,
    // A character X9 removes but the shaper reads (ZWJ, ZWNJ, ...): of no
    // level, so context to the letters on both sides; leading a run, only
    // context, so it adds no cluster.
    Ignorable,
    Drawn,
}

fn role(c: char) -> Role {
    use bidi::Class::*;
    match bidi::class(c) {
        LRI | RLI | FSI | PDI => Role::Isolate,
        LRE | RLE | LRO | RLO | PDF => Role::Embedding,
        _ if matches!(c, '\u{200e}' | '\u{200f}' | '\u{61c}') => Role::Mark,
        BN => Role::Ignorable,
        _ => Role::Drawn,
    }
}

// Whether c only directs the text around it: a mark of direction or an
// explicit embedding, override or isolate control.
pub(super) fn directs(c: char) -> bool {
    matches!(role(c), Role::Isolate | Role::Embedding | Role::Mark)
}

/// Whether c draws something: not a control of direction, nor a character
/// X9 removes (ZWJ, ZWNJ, a soft hyphen, ...).
pub(super) fn draws(c: char) -> bool {
    role(c) == Role::Drawn
}

// Whether Arabic joining passes over c (Joining_Type T): a nonspacing or
// enclosing mark or a format character, but for those ArabicShaping.txt
// gives another type (as HarfRust's table has them).
pub(super) fn transparent(c: char) -> bool {
    use unicode_properties::GeneralCategory::*;
    let other = matches!(c, '\u{600}'..='\u{605}' | '\u{6dd}' | '\u{890}' | '\u{891}' | '\u{8e2}' | '\u{180e}' | '\u{200c}' | '\u{200d}' | '\u{2066}'..='\u{2069}' | '\u{110bd}' | '\u{110cd}');
    matches!(c.general_category(), NonspacingMark | EnclosingMark | Format) && !other || c == '\u{1e94b}'
}

// Whether the shaper keeps c with the character before it when it turns a
// run to shape it (a grapheme's continuation, as HarfRust marks one): a
// mark, ZWJ, an emoji modifier, a halfwidth sound mark or a tag, or an
// Extended_Pictographic character after a ZWJ (the only case HarfRust
// extends the grapheme past ZWJ).
fn continues(prev: char, c: char) -> bool {
    c.general_category_group() == GeneralCategoryGroup::Mark
        || matches!(c, '\u{200d}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{ff9e}' | '\u{ff9f}' | '\u{e0020}'..='\u{e007f}')
        || (prev == '\u{200d}' && ext_pict::is(c))
}

// s in graphemes, as the shaper keeps them when it turns a run.
fn graphemes(s: &[char]) -> Vec<&[char]> {
    s.chunk_by(|&a, &b| continues(a, b)).collect()
}

// A line in runs of one level and one script, each shaped in its direction
// with the text around it as context, set left to right in the order UAX #9
// sees them (bidi::visual, which an isolate's control or a mark of direction
// takes part in, though it draws nothing). A neutral or combining mark, or a
// character joining passes over, takes the script before it in its run of
// one level, or else after, so it stays with the letter it is placed on. A
// run's context is the characters beside it at its level, up to an
// isolate's control, as far as the one it joins to (and its grapheme): a
// scan passes only what joining passes over, which takes no script and so
// is in one run with the letters around it, so a line is shaped in time
// linear in its length.
pub(super) fn shape(font: &harfrust::Font, key: &str, text: &str) -> R<(Vec<Placed>, f64, usize)> {
    use Role::*;
    use harfrust::Script;
    refuse(text)?;
    let lv = bidi::levels(text, None);
    let cs: Vec<char> = text.chars().collect();
    let ro: Vec<Role> = cs.iter().map(|&c| role(c)).collect();
    let n = cs.len();
    let script = |c: char| {
        Some(harfrust::unicode::script(c as u32))
            .filter(|s| c.general_category_group() != GeneralCategoryGroup::Mark && !transparent(c) && ![Script::COMMON, Script::INHERITED, Script::UNKNOWN].contains(s))
    };
    let mut sc: Vec<Option<Script>> = cs.iter().map(|&c| script(c)).collect();
    let passes = |a: usize, b: usize| lv[a] == lv[b] && ro[a] != Isolate && ro[b] != Isolate;
    for i in 1..n {
        if sc[i].is_none() && passes(i - 1, i) {
            sc[i] = sc[i - 1];
        }
    }
    for i in (1..n).rev() {
        if sc[i - 1].is_none() && passes(i - 1, i) {
            sc[i - 1] = sc[i];
        }
    }
    // Runs of what is shaped, of one level and script; an isolate's control,
    // or a mark of direction at another level, ends one and is a run of its
    // own, ordered but not shaped.
    let mut runs: Vec<std::ops::Range<usize>> = Vec::new();
    let mut open = false;
    for i in 0..n {
        match ro[i] {
            Embedding => {}
            Isolate => {
                runs.push(i..i + 1);
                open = false;
            }
            Mark if open && runs.last().is_some_and(|r| lv[r.start] == lv[i]) => {}
            Mark => {
                runs.push(i..i + 1);
                open = false;
            }
            Ignorable | Drawn => match runs.last_mut() {
                Some(r) if open && (lv[r.start], sc[r.start]) == (lv[i], sc[i]) => r.end = i + 1,
                _ => {
                    runs.push(i..i + 1);
                    open = true;
                }
            },
        }
    }
    // The characters beside a run on one side, nearest first, that its
    // shaping may read: up to the first that joins and the rest of its
    // grapheme (before: back to the grapheme's start; after: up to the
    // next). A mark of direction at the run's level parts its grapheme,
    // as it does in the shaped run, so joining does not cross it.
    let context = |level: u8, at: &mut dyn Iterator<Item = usize>, before: bool| -> Vec<char> {
        let (mut out, mut joins, mut last) = (Vec::new(), false, '\0');
        for j in at {
            match ro[j] {
                Isolate => break,
                Mark | Drawn if lv[j] != level => break,
                Embedding => {}
                Ignorable | Mark | Drawn => {
                    let c = cs[j];
                    let cont = continues(last, c);
                    if joins && !before && !cont {
                        break;
                    }
                    out.push(c);
                    joins |= !transparent(c);
                    last = c;
                    if joins && before && !cont {
                        break;
                    }
                }
            }
        }
        out
    };
    let sf = harfrust::ShaperFont::new(font);
    let (mut pen, mut placed, mut clusters) = (0.0, Vec::new(), 0);
    for k in bidi::visual(&runs.iter().map(|r| lv[r.start]).collect::<Vec<u8>>()) {
        let r = &runs[k];
        let level = lv[r.start];
        let Some(first) = (r.start..r.end).find(|&i| ro[i] == Drawn) else { continue };
        let mut pre = context(level, &mut (0..first).rev(), true);
        pre.reverse();
        // Marks of direction stay in the part so the shaper sees the same
        // grapheme boundaries it would inline: dropping one can let a joiner
        // slip across a letter when the shaper turns the run.
        let part: String = (first..r.end).filter(|&i| matches!(ro[i], Ignorable | Mark | Drawn)).map(|i| cs[i]).collect();
        let post = context(level, &mut (r.end..n), false);
        let dir = if level % 2 == 1 { harfrust::Direction::RightToLeft } else { harfrust::Direction::LeftToRight };
        let (p, adv, c) = shape_part(&sf, key, &pre, &part, &post, dir, sc[r.start])?;
        placed.extend(p.into_iter().map(|g| Placed { x: pen + g.x, cluster: clusters + g.cluster, ..g }));
        (pen, clusters) = (pen + adv, clusters + c);
    }
    Ok((placed, pen, clusters))
}

// text shaped in dir as one. A mark of direction (LRM, RLM, ALM) or an
// explicit embedding, override or isolate control has done its work in
// bidi::levels: it is not shaped, so it emits no glyph and no cluster (to
// be tracked). Characters X9 removes leading it (a ZWJ, say) are context
// only: they join the letter after them but add no cluster.
pub(super) fn shape_in(font: &harfrust::Font, key: &str, text: &str, dir: harfrust::Direction, script: Option<harfrust::Script>) -> R<(Vec<Placed>, f64, usize)> {
    let cs: Vec<char> = text.chars().filter(|&c| !directs(c)).collect();
    let lead = cs.iter().take_while(|&&c| role(c) == Role::Ignorable).count();
    let part: String = cs[lead..].iter().collect();
    shape_part(&harfrust::ShaperFont::new(font), key, &cs[..lead], &part, &[], dir, script)
}

// part shaped in dir between the characters before it (pre, as written) and
// after it (post). Of each side the shaper reads only the character nearest
// part that joins (Arabic joining passes over the rest), and that alone is
// given it. The shaper turns a run against its script's own direction to
// shape it, grapheme by grapheme, but not its context: so is the context
// here, each side read from the other a grapheme at a time, each in its own
// order (ZWNJ ZWJ before a run turned is met ZWNJ first). A character X9
// removes (ZWJ, ZWNJ, ...) adds no cluster of its own, to be tracked: it is
// in the cluster set before it. In a right-to-left run, U+2329 / U+232A fall
// back to canonical U+3008 / U+3009 only when the font lacks the legacy
// mirror and provides the canonical mirror.
fn shape_part(
    sf: &harfrust::ShaperFont,
    key: &str,
    pre: &[char],
    part: &str,
    post: &[char],
    dir: harfrust::Direction,
    script: Option<harfrust::Script>,
) -> R<(Vec<Placed>, f64, usize)> {
    use harfrust::Direction::RightToLeft as Rtl;
    if part.is_empty() {
        return Ok((Vec::new(), 0.0, 0));
    }
    let angle_2329 = dir == Rtl && sf.nominal_glyph(0x232a).is_none() && sf.nominal_glyph(0x3009).is_some();
    let angle_232a = dir == Rtl && sf.nominal_glyph(0x2329).is_none() && sf.nominal_glyph(0x3008).is_some();
    // part, as written, names a character the font lacks: map_angles(part)
    // has its characters at the same bytes.
    let map_angles = |s: &mut dyn Iterator<Item = char>| -> String {
        s.map(|c| match c {
            '\u{2329}' if angle_2329 => '\u{3008}',
            '\u{232a}' if angle_232a => '\u{3009}',
            c => c,
        })
        .collect()
    };
    let mut buf = harfrust::Buffer::new();
    buf.push_str(&map_angles(&mut part.chars()));
    buf.set_script(script);
    buf.guess_segment_properties();
    let joins = |c: &&char| !transparent(**c);
    let (before, after) = if reversed(buf.script(), buf.direction(), dir, part) {
        (graphemes(post).iter().flat_map(|g| g.iter().rev()).find(joins).copied(), graphemes(pre).iter().rev().flat_map(|g| g.iter()).find(joins).copied())
    } else {
        (pre.iter().rev().find(joins).copied(), post.iter().find(joins).copied())
    };
    buf.set_pre_context(&before.map_or(String::new(), String::from));
    buf.set_post_context(&after.map_or(String::new(), String::from));
    buf.set_direction(dir);
    harfrust::shape(sf, &mut buf, harfrust::ShapeOptions::new()).map_err(|e| format!("font {key} cannot shape {part:?}: {e:?}"))?;
    let mut starts: Vec<usize> = buf.glyph_infos().iter().map(|i| i.cluster as usize).collect();
    starts.sort_unstable();
    starts.dedup();
    // Classify each cluster once, in constant time per glyph after a linear
    // scan: a cluster is "removed" when no character in it draws (an
    // ignorable or a mark of direction does not advance a cluster), and
    // "mark-only" when every character is a mark of direction or another
    // non-drawing control (dropped: no glyph and no tracking). A cluster
    // that holds a mark of direction beside a visible combining mark
    // keeps its glyphs, so the sheva (U+05B0) HarfRust clusters with the
    // LRM before it stays in the output.
    let mut class: HashMap<u32, (bool, bool)> = HashMap::with_capacity(starts.len());
    for (idx, &at) in starts.iter().enumerate() {
        let end = starts.get(idx + 1).copied().unwrap_or(part.len());
        let (mut all_non_drawn, mut has_mark) = (true, false);
        for c in part[at..end].chars() {
            match role(c) {
                Role::Drawn => all_non_drawn = false,
                Role::Mark => has_mark = true,
                _ => {}
            }
        }
        class.insert(at as u32, (all_non_drawn, all_non_drawn && has_mark));
    }
    let (mut pen, mut placed, mut clusters) = (0.0, Vec::new(), Vec::<u32>::new());
    for (i, p) in buf.glyph_infos().iter().zip(buf.glyph_positions()) {
        let (rem, mk) = class.get(&i.cluster).copied().unwrap_or((false, false));
        if mk {
            // A cluster of only direction marks draws nothing and takes
            // no tracking.
            continue;
        }
        if i.glyph_id == 0 {
            let c = part[i.cluster as usize..].chars().next().unwrap_or('?');
            return Err(format!("font {key} has no glyph for {}", super::char_name(c as u32)));
        }
        if clusters.last() != Some(&i.cluster) && !rem {
            clusters.push(i.cluster);
        }
        placed.push(Placed { id: i.glyph_id as u16, x: pen + p.x_offset as f64, y: p.y_offset as f64, adv: p.x_advance as f64, cluster: clusters.len().saturating_sub(1) });
        pen += p.x_advance as f64;
    }
    Ok((placed, pen, clusters.len()))
}

// Whether the shaper turns part, of script and in dir, to its script's own
// direction (native, as guessed from script) to shape it, as HarfRust's
// ensure_native_direction does: not for a script of no one direction, nor
// digits (or regional indicators) without a letter in a right-to-left
// script set left to right.
fn reversed(script: Option<harfrust::Script>, native: harfrust::Direction, dir: harfrust::Direction, part: &str) -> bool {
    use harfrust::{Direction::*, Script};
    let Some(s) = script else { return false };
    if [Script::OLD_HUNGARIAN, Script::OLD_ITALIC, Script::RUNIC, Script::TIFINAGH].contains(&s) {
        return false;
    }
    let numeric = || {
        !part.chars().any(|c| c.general_category_group() == GeneralCategoryGroup::Letter)
            && part.chars().any(|c| c.general_category() == unicode_properties::GeneralCategory::DecimalNumber || ('\u{1f1e6}'..='\u{1f1ff}').contains(&c))
    };
    native != dir && !(native == RightToLeft && dir == LeftToRight && numeric())
}

// The single-line shaper must only receive one paragraph at a time.
fn refuse(text: &str) -> R<()> {
    match text.chars().find(|&c| bidi::paragraph_break(c)) {
        Some(c) => Err(format!("{text:?} holds {}, the end of a paragraph, where a single line is required", super::char_name(c as u32))),
        None => Ok(()),
    }
}

// The direction text runs, if it runs one way, by the characters it draws.
pub(super) fn direction(text: &str) -> R<Option<harfrust::Direction>> {
    refuse(text)?;
    let lv = bidi::levels(text, None);
    let lv: Vec<u8> = text.chars().zip(lv).filter(|&(c, _)| !directs(c) && !bidi::removed(bidi::class(c))).map(|(_, l)| l).collect();
    Ok(match (lv.iter().any(|l| l % 2 == 1), lv.iter().any(|l| l % 2 == 0)) {
        (true, true) => None,
        (true, false) => Some(harfrust::Direction::RightToLeft),
        _ => Some(harfrust::Direction::LeftToRight),
    })
}
