//! Unicode UAX #9 on one line of one paragraph: P2-P3, X1-X10, then
//! W1-W7, N0-N2 and I1-I2 over each isolating run sequence, L1-L2.
//! Mirroring (L4) is the shaper's, in a right-to-left run.

mod table;

// Matches Unicode Bidi_Class names.
#[allow(clippy::upper_case_acronyms)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Class {
    L,
    R,
    AL,
    EN,
    ES,
    ET,
    AN,
    CS,
    NSM,
    BN,
    B,
    S,
    WS,
    ON,
    LRE,
    LRO,
    RLE,
    RLO,
    PDF,
    LRI,
    RLI,
    FSI,
    PDI,
}

pub(super) fn class(c: char) -> Class {
    use Class::*;
    // The table holds the explicit formatting characters as one class (its
    // last, here ON), each told apart by its character.
    const ALL: [Class; 15] = [L, R, AL, EN, ES, ET, AN, CS, NSM, BN, B, S, WS, ON, ON];
    match c {
        '\u{202a}' => LRE,
        '\u{202b}' => RLE,
        '\u{202c}' => PDF,
        '\u{202d}' => LRO,
        '\u{202e}' => RLO,
        '\u{2066}' => LRI,
        '\u{2067}' => RLI,
        '\u{2068}' => FSI,
        '\u{2069}' => PDI,
        _ => ALL[(table::RUNS[table::RUNS.partition_point(|&r| r >> 4 <= c as u32) - 1] & 15) as usize],
    }
}

pub(super) fn paragraph_break(c: char) -> bool {
    class(c) == Class::B
}

/// Whether X9 removes a character of class k: it has no level of its own.
pub(super) fn removed(k: Class) -> bool {
    use Class::*;
    matches!(k, LRE | RLE | LRO | RLO | PDF | BN)
}

// A paired bracket (BD14, BD15): its pair, named by the opening bracket
// (U+2329 and U+3008 canonically one), and whether it opens.
fn bracket(c: char) -> Option<(u32, bool)> {
    let one = |o: u32| if o == 0x2329 { 0x3008 } else { o };
    let c = c as u32;
    table::BRACKETS.iter().find_map(|&(o, k)| (c == o || c == k).then_some((one(o), c == o)))
}

// BD2: the deepest embedding level.
const MAX_DEPTH: u8 = 125;

/// Each character's level: the paragraph's at para, or (None) as P2-P3
/// find it. A character X9 removes takes the level before it, or the
/// paragraph's at the start.
pub(super) fn levels(text: &str, para: Option<u8>) -> Vec<u8> {
    use Class::*;
    let all: Vec<char> = text.chars().collect();
    let orig: Vec<Class> = all.iter().map(|&c| class(c)).collect();
    let n = all.len();
    let initiator = |k: Class| matches!(k, LRI | RLI | FSI);
    // BD9: each isolate initiator's matching PDI, and each matched PDI's
    // initiator.
    let mut pair = vec![None; n];
    let mut open = Vec::new();
    for i in 0..n {
        match orig[i] {
            LRI | RLI | FSI => open.push(i),
            PDI => {
                if let Some(j) = open.pop() {
                    (pair[i], pair[j]) = (Some(j), Some(i));
                }
            }
            B => open.clear(),
            _ => {}
        }
    }
    // P2-P3: the direction of the first strong character from i on, passing
    // over isolates (to the paragraph's end if one is not closed), up to a
    // matched PDI: the one closing an FSI whose content starts at i.
    let first_strong = |mut i: usize| -> Option<u8> {
        while i < n {
            match orig[i] {
                L => return Some(0),
                R | AL => return Some(1),
                LRI | RLI | FSI => i = pair[i]?,
                PDI if pair[i].is_some() => return None,
                B => return None,
                _ => {}
            }
            i += 1;
        }
        None
    };
    let para = para.unwrap_or_else(|| first_strong(0).unwrap_or(0));
    // X1-X8: each character's embedding level, and its class where an
    // override sets it. A stack entry: its level, override and whether an
    // isolate opened it.
    let mut t = orig.clone();
    let mut lv = vec![para; n];
    let mut stack: Vec<(u8, Option<Class>, bool)> = vec![(para, None, false)];
    let (mut overflow_isolates, mut overflow_embeddings, mut valid_isolates) = (0usize, 0usize, 0usize);
    for i in 0..n {
        let (level, over, _) = stack[stack.len() - 1];
        lv[i] = level;
        let k = orig[i];
        match k {
            LRE | RLE | LRO | RLO | LRI | RLI | FSI => {
                let isolate = initiator(k);
                if isolate && let Some(o) = over {
                    t[i] = o;
                }
                let rtl = matches!(k, RLE | RLO | RLI) || k == FSI && first_strong(i + 1) == Some(1);
                let next = if rtl { (level + 1) | 1 } else { (level + 2) & !1 };
                if next <= MAX_DEPTH && overflow_isolates == 0 && overflow_embeddings == 0 {
                    valid_isolates += isolate as usize;
                    let over = match k {
                        LRO => Some(L),
                        RLO => Some(R),
                        _ => None,
                    };
                    stack.push((next, over, isolate));
                } else if isolate {
                    overflow_isolates += 1;
                } else if overflow_isolates == 0 {
                    overflow_embeddings += 1;
                }
            }
            PDI => {
                if overflow_isolates > 0 {
                    overflow_isolates -= 1;
                } else if valid_isolates > 0 {
                    overflow_embeddings = 0;
                    while stack.pop().is_some_and(|(_, _, isolate)| !isolate) {}
                    valid_isolates -= 1;
                }
                let (level, over, _) = stack[stack.len() - 1];
                lv[i] = level;
                if let Some(o) = over {
                    t[i] = o;
                }
            }
            PDF if overflow_isolates > 0 => {}
            PDF if overflow_embeddings > 0 => overflow_embeddings -= 1,
            PDF => {
                if !stack[stack.len() - 1].2 && stack.len() >= 2 {
                    stack.pop();
                }
            }
            // X8: a paragraph's end closes all.
            B => lv[i] = para,
            BN => {}
            _ => {
                if let Some(o) = over {
                    t[i] = o;
                }
            }
        }
    }
    // X9-X10: the characters kept, in level runs, joined into isolating run
    // sequences across each isolate's content, each resolved on its own.
    let kept: Vec<usize> = (0..n).filter(|&i| !removed(orig[i])).collect();
    let mut runs = Vec::new();
    let mut s = 0;
    for j in 1..=kept.len() {
        if j == kept.len() || lv[kept[j]] != lv[kept[s]] {
            runs.push(s..j);
            s = j;
        }
    }
    let side = |l: u8| if l % 2 == 1 { R } else { L };
    let mut out = lv.clone();
    for r in &runs {
        if orig[kept[r.start]] == PDI && pair[kept[r.start]].is_some() {
            continue;
        }
        let mut seq = kept[r.clone()].to_vec();
        while let Some(&last) = seq.last()
            && initiator(orig[last])
            && let Some(p) = pair[last]
            && let Ok(next) = runs.binary_search_by_key(&p, |r| kept[r.start])
        {
            seq.extend(&kept[runs[next].clone()]);
        }
        let (first, last) = (seq[0], seq[seq.len() - 1]);
        let level = lv[first];
        let before = (0..first).rev().find(|&j| !removed(orig[j])).map_or(para, |j| lv[j]);
        let after = if initiator(orig[last]) { None } else { (last + 1..n).find(|&j| !removed(orig[j])) }.map_or(para, |j| lv[j]);
        let mut ts: Vec<Class> = seq.iter().map(|&i| t[i]).collect();
        let os: Vec<Class> = seq.iter().map(|&i| orig[i]).collect();
        let cs: Vec<char> = seq.iter().map(|&i| all[i]).collect();
        resolve(&cs, &os, &mut ts, level, side(level.max(before)), side(level.max(after)));
        for (&i, k) in seq.iter().zip(ts) {
            out[i] = match (level % 2, k) {
                (0, R) => level + 1,
                (0, AN | EN) => level + 2,
                (1, L | EN | AN) => level + 1,
                _ => level,
            };
        }
    }
    // L1: separators, and whitespace and isolate controls before one or at
    // the end, at the paragraph's level.
    let mut trailing = true;
    for i in (0..n).rev() {
        match orig[i] {
            S | B => {
                out[i] = para;
                trailing = true;
            }
            WS | LRI | RLI | FSI | PDI if trailing => out[i] = para,
            k if removed(k) => {}
            _ => trailing = false,
        }
    }
    for i in (0..n).filter(|&i| removed(orig[i])) {
        out[i] = if i == 0 { para } else { out[i - 1] };
    }
    out
}

// W1-W7, N0-N2 on one isolating run sequence at level, its characters cs
// of classes orig, t as X1-X8 left them: each left L, R, EN or AN for
// I1-I2.
fn resolve(cs: &[char], orig: &[Class], t: &mut [Class], level: u8, sos: Class, eos: Class) {
    use Class::*;
    let n = t.len();
    let e = if level % 2 == 1 { R } else { L };
    for i in 0..n {
        if t[i] == NSM {
            t[i] = match i.checked_sub(1).map(|j| t[j]) {
                None => sos,
                Some(LRI | RLI | FSI | PDI) => ON,
                Some(k) => k,
            };
        }
    }
    let mut strong = sos;
    for k in t.iter_mut() {
        match *k {
            L | R | AL => strong = *k,
            EN if strong == AL => *k = AN,
            _ => {}
        }
    }
    for k in t.iter_mut().filter(|k| **k == AL) {
        *k = R;
    }
    for i in 1..n.saturating_sub(1) {
        let (a, b) = (t[i - 1], t[i + 1]);
        t[i] = match t[i] {
            ES if a == EN && b == EN => EN,
            CS if a == b && matches!(a, EN | AN) => a,
            k => k,
        };
    }
    let mut i = 0;
    while i < n {
        let end = (i..n).find(|&j| t[j] != ET).unwrap_or(n);
        if end > i && ((i > 0 && t[i - 1] == EN) || (end < n && t[end] == EN)) {
            t[i..end].fill(EN);
        }
        i = end.max(i + 1);
    }
    for k in t.iter_mut().filter(|k| matches!(k, ES | ET | CS)) {
        *k = ON;
    }
    let mut strong = sos;
    for k in t.iter_mut() {
        match *k {
            L | R => strong = *k,
            EN if strong == L => *k = L,
            _ => {}
        }
    }
    // N0: each bracket pair (BD16, none at all once 63 are open and one
    // more opens), in the order they open, takes the
    // direction of the strong text inside it: the embedding's if any is, or
    // the other where the text before the pair (or sos) runs that way too.
    let dir = |k: Class| match k {
        L => Some(L),
        R | EN | AN => Some(R),
        _ => None,
    };
    let (mut open, mut pairs) = (Vec::<(u32, usize)>::new(), Vec::new());
    for i in (0..n).filter(|&i| t[i] == ON) {
        match bracket(cs[i]) {
            Some((_, true)) if open.len() == 63 => {
                pairs.clear();
                break;
            }
            Some((p, true)) => open.push((p, i)),
            Some((p, false)) => {
                if let Some(k) = open.iter().rposition(|&(q, _)| q == p) {
                    pairs.push((open[k].1, i));
                    open.truncate(k);
                }
            }
            None => {}
        }
    }
    pairs.sort_unstable();
    for (o, c) in pairs {
        let mut inside = t[o + 1..c].iter().filter_map(|&k| dir(k));
        let Some(first) = inside.next() else { continue };
        let d = if first == e || inside.any(|k| k == e) || t[..o].iter().rev().find_map(|&k| dir(k)).unwrap_or(sos) != first { e } else { first };
        for b in [o, c] {
            t[b] = d;
            for j in (b + 1..n).take_while(|&j| orig[j] == NSM) {
                t[j] = d;
            }
        }
    }
    // N1-N2: a run of neutrals (isolate controls among them) takes the
    // direction of the text on both sides where they agree, else the
    // embedding's.
    let neutral = |k: Class| matches!(k, B | S | WS | ON | LRI | RLI | FSI | PDI);
    let side = |k: Class| if k == L { L } else { R };
    let mut i = 0;
    while i < n {
        let end = (i..n).find(|&j| !neutral(t[j])).unwrap_or(n);
        if end > i {
            let before = if i == 0 { sos } else { side(t[i - 1]) };
            let after = if end == n { eos } else { side(t[end]) };
            t[i..end].fill(if before == after { before } else { e });
        }
        i = end.max(i + 1);
    }
}

/// L2: the indices of items at levels lv, in the order they are seen from
/// left to right.
pub(super) fn visual(lv: &[u8]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..lv.len()).collect();
    let (lo, hi) = (lv.iter().min().map_or(1, |l| l | 1), lv.iter().copied().max().unwrap_or(0));
    for level in (lo..=hi).rev() {
        let mut i = 0;
        while i < order.len() {
            let end = (i..order.len()).find(|&j| lv[order[j]] < level).unwrap_or(order.len());
            order[i..end].reverse();
            i = end + 1;
        }
    }
    order
}
