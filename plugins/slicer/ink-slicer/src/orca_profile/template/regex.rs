//! Zero-dependency linear-time Thompson NFA regex search (for `=~` / `!~`).

use crate::error::{Result, SlicerError};

#[derive(Clone, Debug)]
enum RegexMatcher {
    Any,
    Lit(char),
    Digit,
    Word,
    Space,
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

impl RegexMatcher {
    fn matches(&self, c: char) -> bool {
        match self {
            RegexMatcher::Any => true,
            RegexMatcher::Lit(ch) => c == *ch,
            RegexMatcher::Digit => c.is_ascii_digit(),
            RegexMatcher::Word => c.is_ascii_alphanumeric() || c == '_',
            RegexMatcher::Space => c.is_whitespace(),
            RegexMatcher::Class { negated, ranges } => {
                let hit = ranges.iter().any(|&(lo, hi)| c >= lo && c <= hi);
                if *negated { !hit } else { hit }
            }
        }
    }
}

#[derive(Clone, Debug)]
enum NfaState {
    Match(RegexMatcher, usize),
    Split(usize, usize),
    Jump(usize),
    AnchorStart(usize),
    AnchorEnd(usize),
    Accept,
}

struct NfaBuilder {
    states: Vec<NfaState>,
    chars: Vec<char>,
    pos: usize,
}

impl NfaBuilder {
    fn new(pattern: &str) -> Self {
        Self {
            states: Vec::new(),
            chars: pattern.chars().collect(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn push(&mut self, s: NfaState) -> usize {
        let id = self.states.len();
        self.states.push(s);
        id
    }

    fn push_match(&mut self, matcher: RegexMatcher) -> (usize, usize) {
        let end = self.push(NfaState::Jump(0));
        let start = self.push(NfaState::Match(matcher, end));
        (start, end)
    }

    /// Returns `(start_state, end_state)` where `end_state` is a `Jump(placeholder)` to patch.
    fn parse_alt(&mut self) -> Result<(usize, usize)> {
        let mut branches = vec![self.parse_concat()?];
        while self.peek() == Some('|') {
            self.bump();
            branches.push(self.parse_concat()?);
        }
        if branches.len() == 1 {
            return Ok(branches[0]);
        }
        let end = self.push(NfaState::Jump(0));
        let mut iter = branches.into_iter().rev();
        let (last_s, last_e) = iter.next().unwrap();
        self.states[last_e] = NfaState::Jump(end);
        let mut cur_start = last_s;
        for (bs, be) in iter {
            self.states[be] = NfaState::Jump(end);
            cur_start = self.push(NfaState::Split(bs, cur_start));
        }
        Ok((cur_start, end))
    }

    fn parse_concat(&mut self) -> Result<(usize, usize)> {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            items.push(self.parse_quantified()?);
        }
        if items.is_empty() {
            let e = self.push(NfaState::Jump(0));
            return Ok((e, e));
        }
        for w in items.windows(2) {
            self.states[w[0].1] = NfaState::Jump(w[1].0);
        }
        Ok((items[0].0, items.last().unwrap().1))
    }

    fn parse_quantified(&mut self) -> Result<(usize, usize)> {
        let (s, e) = self.parse_atom()?;
        let Some(q @ ('*' | '+' | '?')) = self.peek() else {
            return Ok((s, e));
        };
        self.bump();
        if self.peek() == Some('?') {
            self.bump();
        }
        let end = self.push(NfaState::Jump(0));
        let split = self.push(NfaState::Split(s, end));
        match q {
            '*' => {
                self.states[e] = NfaState::Jump(split);
                Ok((split, end))
            }
            '+' => {
                self.states[e] = NfaState::Jump(split);
                Ok((s, end))
            }
            _ => {
                self.states[e] = NfaState::Jump(end);
                Ok((split, end))
            }
        }
    }

    fn parse_atom(&mut self) -> Result<(usize, usize)> {
        match self.bump() {
            Some('(') => {
                // Ignore non-capturing `(?:...)` prefix if present.
                if self.peek() == Some('?') && self.chars.get(self.pos + 1) == Some(&':') {
                    self.pos += 2;
                }
                let frag = self.parse_alt()?;
                if self.bump() != Some(')') {
                    return Err(SlicerError::InvalidConfig(
                        "unclosed `(` in template regex".into(),
                    ));
                }
                Ok(frag)
            }
            Some('^') => {
                let end = self.push(NfaState::Jump(0));
                let start = self.push(NfaState::AnchorStart(end));
                Ok((start, end))
            }
            Some('$') => {
                let end = self.push(NfaState::Jump(0));
                let start = self.push(NfaState::AnchorEnd(end));
                Ok((start, end))
            }
            Some('.') => Ok(self.push_match(RegexMatcher::Any)),
            Some('[') => {
                let negated = if self.peek() == Some('^') {
                    self.bump();
                    true
                } else {
                    false
                };
                let mut ranges = Vec::new();
                let mut closed = false;
                while let Some(c) = self.bump() {
                    if c == ']' && !ranges.is_empty() {
                        closed = true;
                        break;
                    }
                    let lo = if c == '\\' {
                        self.bump().unwrap_or('\\')
                    } else {
                        c
                    };
                    if self.peek() == Some('-') && self.chars.get(self.pos + 1) != Some(&']') {
                        self.bump();
                        let hi = match self.bump() {
                            Some('\\') => self.bump().unwrap_or('\\'),
                            Some(h) => h,
                            None => break,
                        };
                        ranges.push((lo, hi));
                    } else {
                        ranges.push((lo, lo));
                    }
                }
                if !closed {
                    return Err(SlicerError::InvalidConfig(
                        "unclosed `[` in template regex".into(),
                    ));
                }
                Ok(self.push_match(RegexMatcher::Class { negated, ranges }))
            }
            Some('\\') => {
                let matcher = match self.bump() {
                    Some('d') => RegexMatcher::Digit,
                    Some('w') => RegexMatcher::Word,
                    Some('s') => RegexMatcher::Space,
                    Some('n') => RegexMatcher::Lit('\n'),
                    Some('t') => RegexMatcher::Lit('\t'),
                    Some('r') => RegexMatcher::Lit('\r'),
                    Some(c) => RegexMatcher::Lit(c),
                    None => RegexMatcher::Lit('\\'),
                };
                Ok(self.push_match(matcher))
            }
            Some(c) => Ok(self.push_match(RegexMatcher::Lit(c))),
            None => Err(SlicerError::InvalidConfig(
                "unexpected end of template regex".into(),
            )),
        }
    }
}

pub(super) fn regex_search(pattern: &str, text: &str) -> Result<bool> {
    let mut b = NfaBuilder::new(pattern);
    let (start, end) = b.parse_alt()?;
    if b.pos != b.chars.len() {
        return Err(SlicerError::InvalidConfig(format!(
            "unexpected trailing token in template regex `/{pattern}/`"
        )));
    }
    let accept = b.push(NfaState::Accept);
    b.states[end] = NfaState::Jump(accept);

    let states = &b.states;
    let text_chars: Vec<char> = text.chars().collect();
    let n = text_chars.len();

    let add_eps = |mut stack: Vec<usize>, cur: &mut [bool], at_start: bool, at_end: bool| {
        while let Some(s) = stack.pop() {
            if cur[s] {
                continue;
            }
            cur[s] = true;
            match states[s] {
                NfaState::Jump(next) => stack.push(next),
                NfaState::Split(a, b) => {
                    stack.push(a);
                    stack.push(b);
                }
                NfaState::AnchorStart(next) if at_start => stack.push(next),
                NfaState::AnchorEnd(next) if at_end => stack.push(next),
                _ => {}
            }
        }
    };

    // Unanchored search: allow a match to begin at any position `0..=n`.
    let mut active = vec![false; states.len()];
    let mut next_active = vec![false; states.len()];
    for pos in 0..=n {
        add_eps(vec![start], &mut active, pos == 0, pos == n);
        if active[accept] {
            return Ok(true);
        }
        if pos == n {
            break;
        }
        next_active.fill(false);
        let ch = text_chars[pos];
        let mut seeds = Vec::new();
        for (sid, &on) in active.iter().enumerate() {
            if on
                && let NfaState::Match(ref m, target) = states[sid]
                && m.matches(ch)
            {
                seeds.push(target);
            }
        }
        add_eps(seeds, &mut next_active, false, pos + 1 == n);
        if next_active[accept] {
            return Ok(true);
        }
        std::mem::swap(&mut active, &mut next_active);
    }
    Ok(false)
}
