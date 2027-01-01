//! A part's search data as one run of bytes, read where it lies: its own (a part made from its
//! record) or its place in a pack (pack.rs), so a catalog read back makes nothing for each word.
//! The index of every part's words (`Index`) is a few runs of bytes too.
//!
//! A record: each section's start then the end (u32s), then the sections: its words (word, weight),
//! the quantities in its text (value, unit, weight), fields (key, value, unit), ranges (key, low,
//! high, unit), dims (key, value), and its name's, lead and kind words. A section is its count then
//! its items; a text, its length then its bytes; numbers, little-endian, a float its bits.
use crate::pack::Pack;
use crate::units::{UNITS, Unit};
use std::sync::Arc;

pub(crate) const WORDS: usize = 0;
pub(crate) const QUANTITIES: usize = 1;
pub(crate) const FIELDS: usize = 2;
pub(crate) const RANGES: usize = 3;
pub(crate) const DIMS: usize = 4;
pub(crate) const NAME: usize = 5;
pub(crate) const LEAD: usize = 6;
pub(crate) const KIND: usize = 7;
const SECTIONS: usize = 8;

/// Bytes a part or index owns, or its place in a pack.
pub(crate) enum Bytes {
    Own(Box<[u8]>),
    Packed(Arc<Pack>, usize, usize),
}

impl Bytes {
    pub(crate) fn get(&self) -> &[u8] {
        match self {
            Bytes::Own(b) => b,
            Bytes::Packed(p, start, end) => &p.bytes[*start..*end],
        }
    }
}

/// Reads bytes in turn: none past their end.
#[derive(Clone)]
pub(crate) struct At<'a> {
    pub(crate) b: &'a [u8],
    pub(crate) at: usize,
}

impl<'a> At<'a> {
    pub(crate) fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(s)
    }
    pub(crate) fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    pub(crate) fn n(&mut self) -> Option<usize> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?) as usize)
    }
    pub(crate) fn f64(&mut self) -> Option<f64> {
        Some(f64::from_bits(u64::from_le_bytes(self.take(8)?.try_into().ok()?)))
    }
    pub(crate) fn str(&mut self) -> Option<&'a str> {
        let n = self.n()?;
        std::str::from_utf8(self.take(n)?).ok()
    }
    fn unit(&mut self) -> Option<Unit> {
        match self.u8()? {
            0 => Some(Unit::Plain),
            1 => Some(Unit::Unread),
            u => (usize::from(u) - 2 < UNITS.len()).then_some(Unit::Of(usize::from(u) - 2)),
        }
    }
}

pub(crate) fn put_n(out: &mut Vec<u8>, n: usize) {
    out.extend_from_slice(&u32::try_from(n).unwrap_or(u32::MAX).to_le_bytes());
}

pub(crate) fn put_str(out: &mut Vec<u8>, s: &str) {
    put_n(out, s.len());
    out.extend_from_slice(s.as_bytes());
}

fn put_f64(out: &mut Vec<u8>, v: f64) {
    out.extend_from_slice(&v.to_bits().to_le_bytes());
}

fn put_unit(out: &mut Vec<u8>, u: Unit) {
    out.push(match u {
        Unit::Plain => 0,
        Unit::Unread => 1,
        Unit::Of(u) => u as u8 + 2,
    });
}

fn word<'a>(a: &mut At<'a>) -> Option<(&'a str, u8)> {
    Some((a.str()?, a.u8()?))
}
fn quantity(a: &mut At) -> Option<(f64, usize, u8)> {
    Some((a.f64()?, a.n().filter(|&u| u < UNITS.len())?, a.u8()?))
}
fn field<'a>(a: &mut At<'a>) -> Option<(&'a str, f64, Unit)> {
    Some((a.str()?, a.f64()?, a.unit()?))
}
fn range<'a>(a: &mut At<'a>) -> Option<(&'a str, (f64, f64, Unit))> {
    Some((a.str()?, (a.f64()?, a.f64()?, a.unit()?)))
}
fn dim<'a>(a: &mut At<'a>) -> Option<(&'a str, f64)> {
    Some((a.str()?, a.f64()?))
}
fn text<'a>(a: &mut At<'a>) -> Option<&'a str> {
    a.str()
}

/// What a search reads of a part, as bytes (see above).
pub(crate) struct Data(pub(crate) Bytes);

/// A part's words, as `Data::encode` takes them.
pub(crate) struct Built<'a> {
    pub(crate) words: &'a std::collections::BTreeMap<String, u8>,
    pub(crate) quantities: &'a [(f64, usize, u8)],
    pub(crate) fields: &'a [(String, f64, Unit)],
    pub(crate) ranges: &'a std::collections::BTreeMap<String, (f64, f64, Unit)>,
    pub(crate) dims: &'a [(String, f64)],
    pub(crate) said: [&'a [String]; 3],
}

impl Data {
    pub(crate) fn encode(d: Built) -> Data {
        let mut out = vec![0; 4 * (SECTIONS + 1)];
        let mut starts = [0; SECTIONS + 1];
        let mut section = |s: usize, out: &mut Vec<u8>, n: usize| {
            starts[s] = out.len();
            put_n(out, n);
        };
        section(WORDS, &mut out, d.words.len());
        for (w, k) in d.words {
            put_str(&mut out, w);
            out.push(*k);
        }
        section(QUANTITIES, &mut out, d.quantities.len());
        for (v, u, w) in d.quantities {
            put_f64(&mut out, *v);
            put_n(&mut out, *u);
            out.push(*w);
        }
        section(FIELDS, &mut out, d.fields.len());
        for (k, v, u) in d.fields {
            put_str(&mut out, k);
            put_f64(&mut out, *v);
            put_unit(&mut out, *u);
        }
        section(RANGES, &mut out, d.ranges.len());
        for (k, (lo, hi, u)) in d.ranges {
            put_str(&mut out, k);
            put_f64(&mut out, *lo);
            put_f64(&mut out, *hi);
            put_unit(&mut out, *u);
        }
        section(DIMS, &mut out, d.dims.len());
        for (k, v) in d.dims {
            put_str(&mut out, k);
            put_f64(&mut out, *v);
        }
        for (s, words) in [NAME, LEAD, KIND].into_iter().zip(d.said) {
            section(s, &mut out, words.len());
            words.iter().for_each(|w| put_str(&mut out, w));
        }
        starts[SECTIONS] = out.len();
        for (i, s) in starts.iter().enumerate() {
            out[4 * i..4 * i + 4].copy_from_slice(&(*s as u32).to_le_bytes());
        }
        Data(Bytes::Own(out.into()))
    }

    /// Whether `b` is a whole record: each section where the header says, each item whole, each
    /// text UTF-8, nothing after; what a record read in place is checked for once.
    pub(crate) fn whole(b: &[u8]) -> bool {
        let mut head = At { b, at: 0 };
        let Some(starts) = (0..=SECTIONS).map(|_| head.n()).collect::<Option<Vec<_>>>() else { return false };
        let items = |s: usize, read: &dyn Fn(&mut At) -> Option<()>| {
            let mut at = At { b, at: starts[s] };
            at.n().is_some_and(|n| (0..n).all(|_| read(&mut at).is_some())) && at.at == starts[s + 1]
        };
        starts[0] == head.at
            && starts[SECTIONS] == b.len()
            && items(WORDS, &|a| word(a).map(drop))
            && items(QUANTITIES, &|a| quantity(a).map(drop))
            && items(FIELDS, &|a| field(a).map(drop))
            && items(RANGES, &|a| range(a).map(drop))
            && items(DIMS, &|a| dim(a).map(drop))
            && [NAME, LEAD, KIND].into_iter().all(|s| items(s, &|a| text(a).map(drop)))
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        self.0.get()
    }

    fn section(&self, s: usize) -> (At<'_>, usize) {
        let b = self.bytes();
        let mut at = At { b, at: At { b, at: 4 * s }.n().unwrap_or(b.len()) };
        let n = at.n().unwrap_or(0);
        (at, n)
    }

    fn items<'a, T: 'a>(&'a self, s: usize, read: fn(&mut At<'a>) -> Option<T>) -> impl Iterator<Item = T> + Clone + 'a {
        let (at, n) = self.section(s);
        (0..n).scan(at, move |at, _| read(at))
    }

    pub(crate) fn count(&self, s: usize) -> usize {
        self.section(s).1
    }

    /// In order, each once.
    pub(crate) fn words(&self) -> impl Iterator<Item = (&str, u8)> + Clone + '_ {
        self.items(WORDS, word)
    }
    pub(crate) fn quantities(&self) -> impl Iterator<Item = (f64, usize, u8)> + Clone + '_ {
        self.items(QUANTITIES, quantity)
    }
    pub(crate) fn fields(&self) -> impl Iterator<Item = (&str, f64, Unit)> + Clone + '_ {
        self.items(FIELDS, field)
    }
    /// In order of their keys, each once.
    pub(crate) fn ranges(&self) -> impl Iterator<Item = (&str, (f64, f64, Unit))> + Clone + '_ {
        self.items(RANGES, range)
    }
    pub(crate) fn range(&self, key: &str) -> Option<(f64, f64, Unit)> {
        self.ranges().find(|(k, _)| *k == key).map(|(_, r)| r)
    }
    pub(crate) fn dims(&self) -> impl Iterator<Item = (&str, f64)> + Clone + '_ {
        self.items(DIMS, dim)
    }
    /// A part's name's words (NAME), the lead words of its name (LEAD), its kind's (KIND).
    pub(crate) fn said(&self, s: usize) -> impl Iterator<Item = &str> + Clone + '_ {
        self.items(s, text)
    }
}

/// Every word of every part, in order, each with the parts that have it (their places, in
/// order) and its weight in each: the words' texts, where each ends, where each's parts end, the
/// parts (u32 place, u8 weight). Owned, or read from a pack in place.
pub(crate) struct Index {
    pub(crate) text: Bytes,
    pub(crate) ends: Bytes,
    pub(crate) has_ends: Bytes,
    pub(crate) has: Bytes,
}

/// The `i`th u32 of `b`; 0 past its end.
fn u32_at(b: &[u8], i: usize) -> usize {
    i.checked_mul(4).and_then(|at| b.get(at..at.checked_add(4)?)).map_or(0, |w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]) as usize)
}

/// Where the `i`th of a run ends at `ends` starts and ends.
fn span(ends: &[u8], i: usize) -> (usize, usize) {
    (if i == 0 { 0 } else { u32_at(ends, i - 1) }, u32_at(ends, i))
}

impl Index {
    /// Of every word of every part (word, part, weight), sorted.
    pub(crate) fn of<'a>(sorted: impl Iterator<Item = (&'a str, u32, u8)>) -> Index {
        let (mut text, mut ends, mut has_ends, mut has) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut last: Option<&str> = None;
        for (w, i, k) in sorted {
            if last != Some(w) {
                if last.is_some() {
                    put_n(&mut ends, text.len());
                    put_n(&mut has_ends, has.len() / 5);
                }
                text.extend_from_slice(w.as_bytes());
                last = Some(w);
            }
            has.extend_from_slice(&i.to_le_bytes());
            has.push(k);
        }
        if last.is_some() {
            put_n(&mut ends, text.len());
            put_n(&mut has_ends, has.len() / 5);
        }
        let own = |b: Vec<u8>| Bytes::Own(b.into());
        Index { text: own(text), ends: own(ends), has_ends: own(has_ends), has: own(has) }
    }

    /// Whether every word ends at or after the last, at a whole character, and has parts, after
    /// the last's; whether the last word and parts end their runs, each part one of `parts`.
    pub(crate) fn whole(&self, parts: usize) -> bool {
        let (text, ends, has_ends, has) = (self.text.get(), self.ends.get(), self.has_ends.get(), self.has.get());
        let n = self.len();
        let Ok(text) = std::str::from_utf8(text) else { return false };
        let (places, rest) = has.as_chunks::<5>();
        ends.len() % 4 == 0
            && has_ends.len() == ends.len()
            && rest.is_empty()
            && (0..n).all(|i| {
                let ((a, b), (x, y)) = (span(ends, i), span(has_ends, i));
                a <= b && text.is_char_boundary(a) && text.is_char_boundary(b) && x < y
            })
            && n.checked_sub(1).map_or(0, |last| u32_at(ends, last)) == text.len()
            && n.checked_sub(1).map_or(0, |last| u32_at(has_ends, last)) == places.len()
            && places.iter().all(|p| (u32::from_le_bytes([p[0], p[1], p[2], p[3]]) as usize) < parts)
    }

    pub(crate) fn len(&self) -> usize {
        self.ends.get().len() / 4
    }

    /// Seek in the sorted vocabulary. An empty prefix visits every word (infix matches).
    pub(crate) fn prefix<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = (&'a str, impl Iterator<Item = (u32, u8)> + 'a)> + 'a {
        let all = self.iter();
        // iter maps a range of word offsets, so nth is constant time.
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if all.clone().nth(mid).unwrap().0 < prefix {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        all.skip(lo).take_while(move |(word, _)| word.starts_with(prefix))
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, impl Iterator<Item = (u32, u8)> + '_)> + Clone + '_ {
        let (ends, has_ends, has) = (self.ends.get(), self.has_ends.get(), self.has.get());
        // Read as UTF-8 once, each word at a whole character (`whole`).
        let text = std::str::from_utf8(self.text.get()).unwrap_or_default();
        let places = has.as_chunks::<5>().0;
        (0..self.len()).map(move |i| {
            let ((a, b), (x, y)) = (span(ends, i), span(has_ends, i));
            let w = text.get(a..b).unwrap_or_default();
            (w, places.get(x..y).unwrap_or_default().iter().map(|p| (u32::from_le_bytes([p[0], p[1], p[2], p[3]]), p[4])))
        })
    }
}
