//! What each body measure's error moves each reaction by, at one moment: per reaction, a list of
//! wrench changes (force, moment about the world's origin), one per measure error that reaches it.
//! What is read is the lists exactly as written, bit for bit, entry for entry and in order.
//!
//! Kept whole, the lists were 96% of the moments a motion's run holds (10.7 of 11.2 GB at 16,384
//! moments). A full robot model with every part weighed and its trains' tensions solved writes, a moment,
//! 252,000 entries over 74 reactions: 155,000 of them the 0, 71,000 a 0 of other signs, 26,000
//! wrenches nearly each its own (24,800), most a body's own change plus what it moves a few train
//! lines' tensions by. So:
//! - a change's wrench reaching several reactions is kept once, and each sign pattern of 0 once;
//! - each reaction's list is coded as bytes: a run of one entry is one token, and a wrench is named
//!   by how far its index is from the last one named;
//! - an entry a train's lines reach is kept as the sum it was written as: the kept terms, a line's
//!   wrench times a scalar kept once a change, and which of its zeros are -0. Each is read back
//!   when written and kept so only if it reads the same bits, else kept whole. Its terms that are
//!   all 0 (the lines a change does not move) are left out: adding a 0 leaves any value other than
//!   0 as it was, so they can change only the sign of a 0 of the sum, and that is kept.
//!
//! There, a moment's lists hold 0.53 MB, from 2.2: 4,500 wrenches whole, 17,000 scalars and
//! 170 KB of code.
//!
//! Behind an Arc, so a moment cloned (`Model::over`'s band) shares them.

use super::V3;
use std::sync::Arc;

/// One term a change adds to reaction `.0`: its wrench, and, where the wrench is a line's (`Writing::lines`)
/// times `-s` term by term, `Some((line, s))`.
pub(super) type Push = (usize, V3, V3, Option<(u32, f64)>);

#[derive(Clone)]
pub struct MassMoves(Arc<Lists>);

struct Lists {
    wrenches: Vec<(V3, V3)>,
    scalars: Vec<f64>,
    lines: Vec<(V3, V3)>,
    /// Reaction r's `lens[r]` entries are coded in `code[starts[r]..]`.
    starts: Vec<u32>,
    lens: Vec<u32>,
    code: Vec<u8>,
}

const ZERO: (V3, V3) = ([0.0; 3], [0.0; 3]);

// A token is a varint whose two low bits say what it is:
// 0: a run of (v >> 2) entries of the 0 (wrench 0);
// 1: one entry, the wrench (v >> 2) (zigzag) past the last named;
// 2: (v >> 2) entries more of the last entry read;
// 3: one entry, a sum of (v >> 2) terms: a varint of which of its six zeros are -0 (bit k for component k), then each
//    term, a varint t: t & 1 == 0, the wrench (t >> 1) (zigzag) past the last named; else line (t >> 2) times the
//    scalar named next (a zigzag varint past the last named), negated where (t >> 1) & 1.
const RUN_OF_ZERO: u64 = 0;
const WRENCH: u64 = 1;
const AGAIN: u64 = 2;
const SUM: u64 = 3;

fn put(code: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        code.push((v as u8) | 0x80);
        v >>= 7;
    }
    code.push(v as u8);
}

fn take(code: &[u8], at: &mut usize) -> u64 {
    let mut v = 0;
    let mut shift = 0;
    loop {
        let b = code[*at];
        *at += 1;
        v |= u64::from(b & 0x7f) << shift;
        if b < 0x80 {
            return v;
        }
        shift += 7;
    }
}

fn zig(d: i64) -> u64 {
    ((d << 1) ^ (d >> 63)) as u64
}

fn unzig(v: u64) -> i64 {
    (v >> 1) as i64 ^ -((v & 1) as i64)
}

fn past(last: &mut u32, d: u64) -> usize {
    *last = u32::try_from(i64::from(*last) + unzig(d)).expect("an index in the moment's");
    *last as usize
}

fn same(a: &(V3, V3), b: &(V3, V3)) -> bool {
    a.0.iter().chain(&a.1).zip(b.0.iter().chain(&b.1)).all(|(x, y)| x.to_bits() == y.to_bits())
}

fn zero(w: &(V3, V3)) -> bool {
    w.0.iter().chain(&w.1).all(|x| *x == 0.0)
}

/// A line's wrench times `-s`, term by term, as the train's tensions write it.
fn times(line: &(V3, V3), s: f64) -> (V3, V3) {
    (line.0.map(|x| -s * x), line.1.map(|x| -s * x))
}

/// Terms summed in order as a change's writing sums them, each zero of the sum then given the sign `minus` says.
fn summed(mut terms: impl Iterator<Item = (V3, V3)>, minus: u64) -> (V3, V3) {
    let mut w = terms.next().expect("a sum of a term at least");
    for (df, dm) in terms {
        for k in 0..3 {
            (w.0[k], w.1[k]) = (w.0[k] + df[k], w.1[k] + dm[k]);
        }
    }
    for k in 0..6 {
        let x = if k < 3 { &mut w.0[k] } else { &mut w.1[k - 3] };
        if *x == 0.0 {
            *x = if minus >> k & 1 == 1 { -0.0 } else { 0.0 };
        }
    }
    w
}

fn minus(w: &(V3, V3)) -> u64 {
    w.0.iter().chain(&w.1).enumerate().filter(|(_, x)| **x == 0.0 && x.is_sign_negative()).fold(0, |m, (k, _)| m | 1 << k)
}

/// One reaction's entries, read in order.
#[derive(Clone)]
pub struct Entries<'a> {
    lists: &'a Lists,
    at: usize,
    left: usize,
    again: u64,
    last: (V3, V3),
    wrench: u32,
    scalar: u32,
}

impl Iterator for Entries<'_> {
    type Item = (V3, V3);

    fn next(&mut self) -> Option<(V3, V3)> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        if self.again > 0 {
            self.again -= 1;
            return Some(self.last);
        }
        let l = self.lists;
        let v = take(&l.code, &mut self.at);
        match v & 3 {
            RUN_OF_ZERO => {
                self.last = ZERO;
                self.again = (v >> 2) - 1;
            }
            WRENCH => self.last = l.wrenches[past(&mut self.wrench, v >> 2)],
            AGAIN => self.again = (v >> 2) - 1,
            _ => {
                let n = v >> 2;
                let minus = take(&l.code, &mut self.at);
                let terms = (0..n).map(|_| {
                    let t = take(&l.code, &mut self.at);
                    if t & 1 == 0 {
                        return l.wrenches[past(&mut self.wrench, t >> 1)];
                    }
                    let s = l.scalars[past(&mut self.scalar, take(&l.code, &mut self.at))];
                    times(&l.lines[(t >> 2) as usize], if t >> 1 & 1 == 1 { -s } else { s })
                });
                self.last = summed(terms, minus);
            }
        }
        Some(self.last)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left, Some(self.left))
    }
}

impl ExactSizeIterator for Entries<'_> {}

impl MassMoves {
    /// Reaction r's changes, in the order written.
    pub fn of(&self, r: usize) -> Entries<'_> {
        let l = &*self.0;
        Entries { lists: l, at: l.starts[r] as usize, left: l.lens[r] as usize, again: 0, last: ZERO, wrench: 0, scalar: 0 }
    }

    pub fn is_empty(&self, r: usize) -> bool {
        self.0.lens[r] == 0
    }

    /// Entries over every reaction.
    pub fn entries(&self) -> usize {
        self.0.lens.iter().map(|&n| n as usize).sum()
    }

    /// Wrenches kept whole: each change's distinct ones and its sums' terms, and each sign pattern of 0 once.
    pub fn kept(&self) -> usize {
        self.0.wrenches.len()
    }

    /// Heap bytes held.
    pub fn bytes(&self) -> usize {
        let l = &*self.0;
        let w = std::mem::size_of::<(V3, V3)>();
        w * (l.wrenches.capacity() + l.lines.capacity()) + 8 * l.scalars.capacity() + 4 * (l.starts.capacity() + l.lens.capacity()) + l.code.capacity()
    }

    pub fn shares(&self, other: &MassMoves) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Entry {
    Wrench(u32),
    /// `terms[at..at + n]` summed, its zeros' signs `minus`.
    Sum {
        at: u32,
        n: u32,
        minus: u8,
    },
}

#[derive(Clone, Copy)]
enum Term {
    Wrench(u32),
    Line { line: u32, scalar: u32, negated: bool },
}

/// Lists written change by change, each change's pushes summed in order for each reaction they reach. A
/// change's entries with the same bits share one wrench, every change's exact 0 the first, and every
/// change's 0 of some other signs (a tension's move of -0 times a line's direction) one wrench for those
/// signs: on a full robot model with its trains' tensions solved, 40,790 of a moment's 50,644 wrenches were such
/// zeros, each change's own.
pub(super) struct Writing {
    wrenches: Vec<(V3, V3)>,
    scalars: Vec<f64>,
    lines: Vec<(V3, V3)>,
    lists: Vec<Vec<Entry>>,
    terms: Vec<Term>,
    /// The signed zeros kept, at most one for each of the 64 ways their signs fall.
    zeros: Vec<u32>,
    /// A change's sum for each reaction, in the order it first reaches them, and its terms other than 0.
    order: Vec<usize>,
    sums: Vec<Option<(V3, V3)>>,
    parts: Vec<Vec<((V3, V3), Option<(u32, f64)>)>>,
}

impl Writing {
    pub(super) fn new(reactions: usize) -> Writing {
        Writing {
            wrenches: vec![ZERO],
            scalars: Vec::new(),
            lines: Vec::new(),
            lists: vec![Vec::new(); reactions],
            terms: Vec::new(),
            zeros: Vec::new(),
            order: Vec::new(),
            sums: vec![None; reactions],
            parts: vec![Vec::new(); reactions],
        }
    }

    /// Each line's wrench, which a push's `(line, s)` is times `-s`.
    pub(super) fn lines(&mut self, lines: Vec<(V3, V3)>) {
        self.lines = lines;
    }

    /// One change: its pushes summed in order for each reaction they reach, one entry each.
    pub(super) fn change(&mut self, pushes: &[Push]) {
        if pushes.is_empty() {
            return;
        }
        // Fast path for a single body/static push with no line reference (most changes):
        // no summing, no `parts`, and `wrenches[first..]` is empty.
        if pushes.len() == 1 && pushes[0].3.is_none() {
            let (r, df, dm, _) = pushes[0];
            let w = (df, dm);
            let entry = if same(&w, &ZERO) {
                Entry::Wrench(0)
            } else if zero(&w) {
                Entry::Wrench(match self.zeros.iter().find(|&&i| same(&self.wrenches[i as usize], &w)) {
                    Some(&i) => i,
                    None => {
                        let i = self.kept(w);
                        self.zeros.push(i);
                        i
                    }
                })
            } else {
                Entry::Wrench(self.kept(w))
            };
            self.lists[r].push(entry);
            return;
        }
        let any_line = !self.lines.is_empty() && pushes.iter().any(|p| p.3.is_some());
        for &(r, df, dm, line) in pushes {
            match &mut self.sums[r] {
                Some(e) => (0..3).for_each(|k| (e.0[k], e.1[k]) = (e.0[k] + df[k], e.1[k] + dm[k])),
                e @ None => {
                    *e = Some((df, dm));
                    self.order.push(r);
                }
            }
            if any_line && !zero(&(df, dm)) {
                self.parts[r].push(((df, dm), line));
            }
        }
        let (first, first_scalar) = (self.wrenches.len(), self.scalars.len());
        for i in 0..self.order.len() {
            let r = self.order[i];
            let w = self.sums[r].take().expect("a reaction reached");
            let entry = if same(&w, &ZERO) {
                Entry::Wrench(0)
            } else if zero(&w) {
                Entry::Wrench(match self.zeros.iter().find(|&&i| same(&self.wrenches[i as usize], &w)) {
                    Some(&i) => i,
                    None => {
                        let i = self.kept(w);
                        self.zeros.push(i);
                        i
                    }
                })
            } else if let Some(j) = self.wrenches[first..].iter().position(|x| same(x, &w)) {
                Entry::Wrench(index(first + j))
            } else if any_line {
                let parts = std::mem::take(&mut self.parts[r]);
                let e = self.sum(&w, &parts, first, first_scalar).unwrap_or_else(|| Entry::Wrench(self.kept(w)));
                self.parts[r] = parts;
                e
            } else {
                Entry::Wrench(self.kept(w))
            };
            self.lists[r].push(entry);
            if any_line {
                self.parts[r].clear();
            }
        }
        self.order.clear();
    }

    /// `w` as the sum of its terms, if some are a line's, it reads back as `w` to the bit, and its lines'
    /// scalars new to the change take fewer bytes than `w` whole.
    fn sum(&mut self, w: &(V3, V3), parts: &[((V3, V3), Option<(u32, f64)>)], first: usize, first_scalar: usize) -> Option<Entry> {
        let known = self.lines.len();
        let on_line = |line: Option<(u32, f64)>| line.filter(|(l, _)| (*l as usize) < known);
        if !parts.iter().any(|p| on_line(p.1).is_some()) {
            return None;
        }
        let minus = minus(w);
        let read = summed(parts.iter().map(|&(t, line)| on_line(line).map_or(t, |(l, s)| times(&self.lines[l as usize], s))), minus);
        let new = |s: f64| !self.scalars[first_scalar..].iter().any(|x| x.to_bits() == s.to_bits() || x.to_bits() == (-s).to_bits());
        let scalar_bytes: usize = parts.iter().filter_map(|p| on_line(p.1)).filter(|&(_, s)| new(s)).count() * 8;
        if !same(&read, w) || scalar_bytes >= std::mem::size_of::<(V3, V3)>() {
            return None;
        }
        let at = index(self.terms.len());
        for &(t, line) in parts {
            let term = match on_line(line) {
                Some((line, s)) => {
                    let found = self.scalars[first_scalar..].iter().position(|x| x.to_bits() == s.to_bits() || x.to_bits() == (-s).to_bits());
                    let scalar = match found {
                        Some(j) => index(first_scalar + j),
                        None => {
                            self.scalars.push(s);
                            index(self.scalars.len() - 1)
                        }
                    };
                    Term::Line { line, scalar, negated: self.scalars[scalar as usize].to_bits() != s.to_bits() }
                }
                None => Term::Wrench(match self.wrenches[first..].iter().position(|x| same(x, &t)) {
                    Some(j) => index(first + j),
                    None => self.kept(t),
                }),
            };
            self.terms.push(term);
        }
        Some(Entry::Sum { at, n: index(parts.len()), minus: minus as u8 })
    }

    fn kept(&mut self, w: (V3, V3)) -> u32 {
        self.wrenches.push(w);
        index(self.wrenches.len() - 1)
    }

    /// Reaction r's list replaced by `w` alone.
    pub(super) fn only(&mut self, r: usize, w: (V3, V3)) {
        let i = self.kept(w);
        self.lists[r] = vec![Entry::Wrench(i)];
    }

    pub(super) fn done(mut self) -> MassMoves {
        // Only the lines some sum reads are kept, renumbered.
        let mut renumbered = vec![u32::MAX; self.lines.len()];
        let mut lines = Vec::new();
        for t in &mut self.terms {
            if let Term::Line { line, .. } = t {
                let new = &mut renumbered[*line as usize];
                if *new == u32::MAX {
                    *new = index(lines.len());
                    lines.push(self.lines[*line as usize]);
                }
                *line = *new;
            }
        }
        let (mut starts, mut lens, mut code) = (Vec::with_capacity(self.lists.len()), Vec::with_capacity(self.lists.len()), Vec::new());
        for list in &self.lists {
            starts.push(index(code.len()));
            lens.push(index(list.len()));
            let (mut wrench, mut scalar) = (0u32, 0u32);
            let name = |code: &mut Vec<u8>, last: &mut u32, i: u32, tag: u64, shift: u32| {
                put(code, zig(i64::from(i) - i64::from(*last)) << shift | tag);
                *last = i;
            };
            let mut k = 0;
            while k < list.len() {
                let run = list[k..].iter().take_while(|e| **e == list[k]).count();
                match list[k] {
                    Entry::Wrench(0) => put(&mut code, (run as u64) << 2 | RUN_OF_ZERO),
                    Entry::Wrench(i) => {
                        name(&mut code, &mut wrench, i, WRENCH, 2);
                        if run > 1 {
                            put(&mut code, ((run - 1) as u64) << 2 | AGAIN);
                        }
                    }
                    Entry::Sum { at, n, minus } => {
                        put(&mut code, u64::from(n) << 2 | SUM);
                        put(&mut code, u64::from(minus));
                        for t in &self.terms[at as usize..at as usize + n as usize] {
                            match *t {
                                Term::Wrench(i) => name(&mut code, &mut wrench, i, 0, 1),
                                Term::Line { line, scalar: s, negated } => {
                                    put(&mut code, (u64::from(line) << 1 | u64::from(negated)) << 1 | 1);
                                    name(&mut code, &mut scalar, s, 0, 0);
                                }
                            }
                        }
                        if run > 1 {
                            put(&mut code, ((run - 1) as u64) << 2 | AGAIN);
                        }
                    }
                }
                k += run;
            }
        }
        self.wrenches.shrink_to_fit();
        self.scalars.shrink_to_fit();
        lines.shrink_to_fit();
        code.shrink_to_fit();
        MassMoves(Arc::new(Lists { wrenches: self.wrenches, scalars: self.scalars, lines, starts, lens, code }))
    }
}

fn index(i: usize) -> u32 {
    u32::try_from(i).expect("under 2^32")
}
