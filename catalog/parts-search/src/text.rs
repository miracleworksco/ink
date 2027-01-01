use crate::units::{round, unit};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Gap {
    Space,
    Hyphen,
    Other,
}

const NUMBERS: [&str; 12] = ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];

pub(crate) fn is_num_char(c: char) -> bool {
    c.is_ascii_digit() || c == '.' || c == '/'
}

pub(crate) fn spaced_runs(s: &str) -> Vec<(String, Gap)> {
    let c: Vec<char> = s.chars().collect();
    let digit = |i: usize| c.get(i).is_some_and(char::is_ascii_digit);
    let mut out = vec![(String::new(), Gap::Space)];
    for (i, &ch) in c.iter().enumerate() {
        let after = i > 0 && digit(i - 1);
        let run = &mut out.last_mut().unwrap().0;
        match ch {
            '"' if after => run.push_str("in"),
            '°' if after => run.push_str("deg"),
            '²' => run.push('2'),
            '×' if (after && digit(i + 1)) || (run.is_empty() && i > 0 && c.get(i + 1).is_some_and(|c| c.is_whitespace())) => run.push('x'),
            '/' if after && digit(i + 1) => run.push('/'),
            ch if ch.is_alphanumeric() || ch == '.' => run.push(ch),
            ch => {
                let g = if ch.is_whitespace() || ch == '°' {
                    Gap::Space
                } else if matches!(ch, '-' | '–' | '−') {
                    Gap::Hyphen
                } else {
                    Gap::Other
                };
                out.push((String::new(), g));
            }
        }
    }
    let mut kept = Vec::new();
    let mut gap: Option<Gap> = None;
    for (r, g) in out {
        gap = Some(match gap {
            None => g,
            Some(Gap::Space) if g == Gap::Space => Gap::Space,
            Some(_) => Gap::Other,
        });
        if !r.trim_matches('.').is_empty() {
            kept.push((r, gap.take().unwrap_or(Gap::Space)));
        }
    }
    kept
}

pub(crate) fn number(w: &str) -> Option<f64> {
    if !w.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    match w.split_once('/') {
        Some((a, b)) => match (a.parse::<u64>(), b.parse::<u64>()) {
            (Ok(a), Ok(b)) if b > 1 && b.is_power_of_two() && a % 2 == 1 => Some(a as f64 / b as f64),
            _ => None,
        },
        None => w.chars().all(|c| c.is_ascii_digit() || c == '.').then(|| w.parse().ok()).flatten(),
    }
}

pub(crate) fn numeral(w: &str) -> bool {
    w.starts_with(|c: char| c.is_ascii_digit()) && w.chars().all(is_num_char)
}

/// A hyphenated numeric code (imperial thread `#10-32`, `1/4-20`, or numeric part code `59-780`).
pub(crate) fn numeric_code(w: &str) -> bool {
    numeral(w) || w.split_once('-').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && numeral(a) && numeral(b))
}

fn split_alpha_digit(s: &str) -> Option<(&str, &str)> {
    let n = s.find(|c: char| c.is_ascii_digit())?;
    (n > 0 && s[..n].chars().all(char::is_alphabetic)).then_some((&s[..n], &s[n..]))
}

fn leading_numeral(s: &str) -> Option<&str> {
    let head = s.split(['x', 'X']).next().unwrap_or(s);
    let end = head.find(|c: char| !is_num_char(c)).unwrap_or(head.len());
    let cand = head[..end].trim_end_matches('.');
    (!cand.is_empty() && numeral(cand)).then_some(cand)
}

fn trailing_numeral(s: &str) -> Option<&str> {
    let s = s.trim_matches('.');
    if numeral(s) {
        return Some(s);
    }
    split_alpha_digit(s).map(|(_, rest)| rest).filter(|r| numeral(r))
}

/// Parses an explicit hyphenated numeric designation from a query token (e.g. `10-32`, `#10-32`,
/// `No10-32`, `1/4-20`, `10-32x0.5in`), returning `(code, optional_tail_after_x)`.
pub(crate) fn dashed_numeric_query(raw: &str) -> Option<(String, Option<&str>)> {
    let t = raw.trim_matches(|c: char| matches!(c, ',' | ';' | '(' | ')'));
    let t = t.strip_prefix('#').unwrap_or(t);
    let (left, right_all) = t.split_once('-')?;
    let left = ["no.", "no"]
        .into_iter()
        .find_map(|prefix| {
            let (head, tail) = left.split_at_checked(prefix.len())?;
            (head.eq_ignore_ascii_case(prefix) && tail.starts_with(|c: char| c.is_ascii_digit())).then_some(tail)
        })
        .unwrap_or(left);
    if !numeral(left) {
        return None;
    }
    let (right, tail) = match right_all.find(['x', 'X', '×']) {
        Some(idx) => {
            let ch_len = right_all[idx..].chars().next().map_or(1, char::len_utf8);
            let after = &right_all[idx + ch_len..];
            (&right_all[..idx], (!after.is_empty()).then_some(after))
        }
        None => (right_all, None),
    };
    numeral(right).then(|| (format!("{left}-{right}"), tail))
}

pub(crate) fn quantities(runs: &[(String, Gap)]) -> Vec<(f64, usize)> {
    let mut out = Vec::new();
    for (i, (r, _)) in runs.iter().enumerate() {
        let sizes: Vec<&str> = r.split('x').collect();
        let (last, rest) = sizes.split_last().unwrap();
        let split = last.find(|c: char| !is_num_char(c)).unwrap_or(last.len());
        let (n, u) = if split < last.len() {
            (&last[..split], unit(&last[split..]))
        } else {
            let gap = |j: usize| runs.get(j).map(|r| r.1);
            let own = match gap(i + 1) {
                Some(Gap::Space) => true,
                Some(Gap::Hyphen) => gap(i) != Some(Gap::Hyphen) && gap(i + 2) != Some(Gap::Hyphen),
                _ => false,
            };
            (*last, runs.get(i + 1).filter(|_| own).and_then(|(n, _)| unit(n)))
        };
        let values: Option<Vec<f64>> = rest.iter().copied().chain([n]).map(number).collect();
        if let (Some(values), Some(u)) = (values, u) {
            out.extend(values.into_iter().map(|v| (round(v), u)));
        }
    }
    out
}

pub(crate) fn words<'a>(runs: impl IntoIterator<Item = &'a str>) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for t in runs {
        let t = t.trim_matches('.').to_lowercase();
        let t = NUMBERS.iter().position(|n| *n == t).map_or(t, |i| (i + 1).to_string());
        let c: Vec<char> = t.chars().collect();
        let digit = |i: usize| c.get(i).is_some_and(char::is_ascii_digit);
        let mut sizes = vec![String::new()];
        for (i, &ch) in c.iter().enumerate() {
            if ch == 'x' && i > 0 && digit(i - 1) && digit(i + 1) {
                sizes.push(String::new());
            } else {
                sizes.last_mut().unwrap().push(ch);
            }
        }
        let mut these: Vec<(String, bool)> = sizes
            .into_iter()
            .flat_map(|w| match w.find(|c: char| !is_num_char(c)) {
                Some(n) if n > 0 && w.starts_with(|c: char| c.is_ascii_digit()) && w[n..].chars().all(char::is_alphabetic) => {
                    vec![(w[..n].trim_end_matches('.').to_string(), true), (w[n..].to_string(), false)]
                }
                _ => vec![(w, true)],
            })
            .collect();
        if these.len() > 1 {
            these.push((t, false));
        }
        out.extend(these.into_iter().filter(|(t, _)| !t.is_empty()));
    }
    out
}

pub(crate) fn words_in(s: &str) -> Vec<(String, bool)> {
    words(spaced_runs(s).iter().map(|(r, _)| r.as_str()))
}

pub(crate) fn needed_words(s: &str) -> Vec<String> {
    words_in(s).into_iter().filter(|(_, needed)| *needed).map(|(w, _)| w).collect()
}

/// In a name like O-ring the letter qualifies the next word. Keep that pair
/// alongside the two searchable words, including when a record uses a space.
pub(crate) fn letter_pair(runs: &[(String, Gap)]) -> Option<String> {
    let [(letter, _), (word, Gap::Hyphen | Gap::Space)] = runs else { return None };
    let word = word.trim_end_matches('.');
    let [initial] = letter.as_bytes() else { return None };
    (initial.is_ascii_alphabetic() && word.len() > 1 && word.chars().all(char::is_alphabetic)).then(|| format!("{letter}-{word}").to_lowercase())
}

pub(crate) fn tokens(runs: &[(String, Gap)]) -> impl Iterator<Item = String> {
    let mut out: Vec<String> = words(runs.iter().map(|(r, _)| r.as_str())).into_iter().map(|(t, _)| t).collect();
    out.extend(runs.windows(2).filter_map(letter_pair));
    for (i, (t, _)) in runs.iter().enumerate() {
        // Supplier descriptions also spell M8x1.25 as "M8 x 1.25 mm".
        if t.strip_prefix(['M', 'm']).is_some_and(numeral)
            && let [(_, _), (by, Gap::Space), (size, Gap::Space), ..] = &runs[i..]
            && by.eq_ignore_ascii_case("x")
            && numeral(size.trim_end_matches("mm"))
        {
            out.push(format!("{t}x{size}").to_lowercase());
        }
        if let Some(left) = trailing_numeral(t)
            && let Some((next, Gap::Hyphen)) = runs.get(i + 1)
            && let Some(right) = leading_numeral(next)
        {
            out.push(format!("{left}-{right}").to_lowercase());
        }
        if t.chars().all(char::is_alphabetic)
            && let Some((next, _)) = runs.get(i + 1).filter(|(r, _)| r.starts_with(|c: char| c.is_ascii_digit()))
        {
            out.push(format!("{t}{next}").to_lowercase());
        }
        if let Some((alpha, rest)) = split_alpha_digit(t) {
            out.push(alpha.to_lowercase());
            out.extend(words([rest]).into_iter().map(|(t, _)| t));
        }
    }
    out.into_iter()
}

/// Closest spelling, breaking ties alphabetically. Reuse three edit-distance rows
/// across candidates so adjacent transpositions can still reach two rows back.
pub(crate) fn closest<'a>(name: &str, candidates: impl Iterator<Item = &'a str>) -> Option<String> {
    let n = name.chars().count();
    let most = (n / 3).max(1);
    let mut candidates = candidates.map(|c| (c, c.chars().count())).filter(|(_, k)| k.abs_diff(n) <= most).peekable();
    candidates.peek()?;
    let name: Vec<_> = name.chars().collect();
    let mut rows = std::array::from_fn(|_| vec![0; n + 1]);
    let mut distance = |word: &str| {
        rows[2].iter_mut().enumerate().for_each(|(i, d)| *d = i);
        let mut last = None;
        for (i, c) in word.chars().enumerate() {
            rows.rotate_left(1);
            let [before, prev, cur] = &mut rows;
            cur[0] = i + 1;
            for j in 1..=n {
                cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + usize::from(name[j - 1] != c));
                if j > 1 && name[j - 2] == c && last == Some(name[j - 1]) {
                    cur[j] = cur[j].min(before[j - 2] + 1);
                }
            }
            last = Some(c);
        }
        rows[2][n]
    };

    // Even with free rearrangement, every unpaired character of the longer
    // spelling costs an edit. Folding Unicode into ASCII buckets can only
    // overcount pairs, so it never rules out a possible match.
    let bucket = |c: char| c as usize % 128;
    let mut counts = [0usize; 128];
    for &c in &name {
        counts[bucket(c)] += 1;
    }
    let mut best = None;
    for (word, k) in candidates {
        let limit = best.map_or(most, |(d, _)| d);
        if k.abs_diff(n) > limit {
            continue;
        }
        let mut left = counts;
        let mut pairs = 0;
        for c in word.chars() {
            let count = &mut left[bucket(c)];
            if *count > 0 {
                *count -= 1;
                pairs += 1;
            }
        }
        if n.max(k) - pairs > limit {
            continue;
        }
        let d = distance(word);
        if d <= limit && d < n.max(k) && best.is_none_or(|old| (d, word) < old) {
            best = Some((d, word));
        }
    }
    best.map(|(_, c)| format!("did you mean '{c}'?"))
}

#[test]
fn spelling_keeps_ties_at_the_edit_limit() {
    assert_eq!(closest("a×b", ["axb", "ab×"].into_iter()).as_deref(), Some("did you mean 'ab×'?"));
    assert_eq!(closest("aaaabb", ["aaaacc", "aaaa"].into_iter()).as_deref(), Some("did you mean 'aaaa'?"));
    // The same bucket counts do not make these close enough.
    assert_eq!(closest("aaa", ["ááa"].into_iter()), None);
}
